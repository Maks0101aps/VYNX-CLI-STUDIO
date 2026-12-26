//! Типы команд, событий и параметров запуска контроллера.
use std::collections::BTreeMap;
use std::path::PathBuf;

use tokio::sync::{mpsc, watch};
use vynx_agents::{ProviderStatus, RunEvent};
use vynx_core::config::{ProjectConfig, ProviderConfig, TeamStepConfig};
use vynx_core::trust::TrustState;
use vynx_core::worktree::PruneReport;
use vynx_core::{AccessMode, MergeStrategy, ProviderId, RunRecord, StepRecord};

/// Назначение запуска из UI: чат, цепочка команды или проверка доступа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunPurpose {
    Chat,
    Team,
    AccessCheck(ProviderId),
}

/// Параметры одного запуска (чистые данные, без каналов отмены).
///
/// Каналы отмены создаёт и удерживает [`crate::Controller`] (либо вызывающий
/// `execute_run` через [`RunControl`]), поэтому отмена идёт командами контроллера.
#[derive(Debug, Clone)]
pub struct RunSpec {
    pub id: String,
    pub purpose: RunPurpose,
    pub project: PathBuf,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    /// Пусто для одиночного запуска; иначе план цепочки.
    pub team: Vec<TeamStepConfig>,
    pub task: String,
    pub provider: ProviderId,
    pub model: Option<String>,
    pub access: AccessMode,
    /// Изолированный запуск в worktree (одиночный агент или параллельная команда).
    pub isolated: bool,
    /// Независимые шаги команды параллельно.
    pub parallel: bool,
    /// Максимум одновременно выполняемых шагов.
    pub jobs: usize,
    /// Стратегия сведения результатов worktree.
    pub merge: MergeStrategy,
    /// Лимит времени на шаг в секундах (`None` — из конфига провайдера или по умолчанию).
    pub timeout: Option<u64>,
}

impl RunSpec {
    /// Одношаговый запуск одного агента.
    pub fn single(
        project: PathBuf,
        configs: BTreeMap<ProviderId, ProviderConfig>,
        provider: ProviderId,
        task: String,
        access: AccessMode,
    ) -> Self {
        Self {
            id: vynx_core::new_run_id(),
            purpose: RunPurpose::Chat,
            project,
            configs,
            team: Vec::new(),
            task,
            provider,
            model: None,
            access,
            isolated: false,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            timeout: None,
        }
    }
}

/// Приёмные концы `watch`-каналов отмены запуска и одного шага (шаг нумеруется с 1).
#[derive(Debug, Clone)]
pub struct RunControl {
    pub cancel: watch::Receiver<bool>,
    pub cancel_step: watch::Receiver<Option<usize>>,
}

impl RunControl {
    /// Создать пару каналов и вернуть `(контроль, отправитель общей отмены, отправитель отмены шага)`.
    pub fn channel() -> (Self, watch::Sender<bool>, watch::Sender<Option<usize>>) {
        let (cancel_tx, cancel) = watch::channel(false);
        let (step_tx, cancel_step) = watch::channel(None);
        (
            Self {
                cancel,
                cancel_step,
            },
            cancel_tx,
            step_tx,
        )
    }
}

/// Команды от UI к асинхронному [`crate::Controller`].
#[derive(Debug)]
pub enum Command {
    /// Запустить шаги/одиночного агента в фоновой задаче. Перед стартом
    /// контроллер сам проверяет доверие проекту.
    StartRun(RunSpec),
    /// Отменить конкретный активный запуск (`run_id`).
    CancelRun { run_id: String },
    /// Отменить один шаг активного запуска (`step` — номер шага с 1).
    CancelStep { run_id: String, step: usize },
    /// Отменить все активные запуски (остальные задачи контроллера продолжают жить).
    CancelAll,
    /// Фоновая проверка версий всех провайдеров по заданным конфигурациям.
    RefreshProbes {
        configs: BTreeMap<ProviderId, ProviderConfig>,
    },
    /// Выдать доверие текущим разрешениям проекта.
    GrantTrust {
        project: PathBuf,
        config: ProjectConfig,
    },
    /// Отозвать доверие проекта.
    RevokeTrust { project: PathBuf },
    /// Сохранить конфиг проекта с проверкой, что файл не менялся снаружи с момента чтения.
    SaveConfig {
        project: PathBuf,
        config: ProjectConfig,
        expected_original: Option<Vec<u8>>,
    },
    /// Прочитать историю запусков (при `project = Some(p)` — только этого проекта).
    LoadHistory {
        project: Option<PathBuf>,
        limit: usize,
    },
    /// Удалить осиротевшие worktree и временные ветки.
    PruneWorktrees,
    /// Отменить активные запуски и остановить цикл контроллера. Запущенные задачи
    /// завершат сохранение `RunRecord` и пришлют `RunCompleted`, пока жив получатель.
    Shutdown,
}

/// Успешный результат команды доверия.
#[derive(Debug, Clone)]
pub struct TrustChange {
    pub state: TrustState,
    pub message: String,
    /// Для отзыва: было ли удалено существующее правило доверия.
    pub removed: bool,
}

/// Успешный результат сохранения конфигурации проекта.
#[derive(Debug, Clone)]
pub struct SavedConfig {
    pub config: ProjectConfig,
    pub original: Option<Vec<u8>>,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    pub trust_state: TrustState,
}

/// События контроллера обратно в UI.
///
/// Первые шесть вариантов повторяют прежний жизненный цикл `TuiMsg`, поэтому
/// модель состояния TUI и будущая Studio обрабатывают один и тот же поток.
#[derive(Debug)]
pub enum AppEvent {
    ProbeFinished(Box<ProviderStatus>),
    RunPrepared {
        run_id: String,
    },
    /// `index` — индекс шага с нуля (как в массиве `steps` UI).
    StepStarted {
        run_id: String,
        index: usize,
    },
    StepFinished {
        run_id: String,
        step: Box<StepRecord>,
    },
    RunEvent {
        run_id: String,
        event: RunEvent,
    },
    RunCompleted {
        run_id: String,
        record: Box<RunRecord>,
        exec_error: Option<String>,
    },
    TrustUpdated {
        project: PathBuf,
        outcome: Result<TrustChange, String>,
    },
    ConfigSaved {
        project: PathBuf,
        outcome: Result<SavedConfig, String>,
    },
    HistoryLoaded {
        project: Option<PathBuf>,
        outcome: Result<Vec<RunRecord>, String>,
    },
    WorktreesPruned {
        outcome: Result<PruneReport, String>,
    },
}

/// Вспомогательный алиас канала исходящих событий в раннере.
pub(crate) type EventSender = mpsc::UnboundedSender<AppEvent>;
