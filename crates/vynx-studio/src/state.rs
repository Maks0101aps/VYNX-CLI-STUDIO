//! UI-независимое состояние всех экранов VYNX Studio (9 разделов, как в TUI).
//!
//! Модель не знает про Slint и tokio-рантайм: методы возвращают команды
//! [`vynx_app::Command`], а [`AppEvent`] обновляют поля. Это позволяет тестировать
//! логику экранов без открытия окна и без фоновых потоков.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use vynx_agents::{AgentEvent, RunEvent};
use vynx_app::ops::{self, ProjectBundle};
use vynx_app::{AppEvent, Command, RunPurpose, RunSpec};
use vynx_core::config::{ProjectConfig, ProviderConfig};
use vynx_core::trust::TrustState;
use vynx_core::{
    AccessMode, MergeStrategy, ProviderId, RunRecord, RunStatus, format_duration, new_run_id,
};

pub const MENU_LABELS: [&str; 9] = [
    "Чат",
    "Команда агентов",
    "Диагностика",
    "Модели и роли",
    "История задач",
    "Доверие проекту",
    "Статистика токенов",
    "Проверка доступа",
    "Смена проекта",
];

pub const TAB_CHAT: usize = 0;
pub const TAB_TEAM: usize = 1;
pub const TAB_DIAGNOSTICS: usize = 2;
pub const TAB_SETTINGS: usize = 3;
pub const TAB_HISTORY: usize = 4;
pub const TAB_TRUST: usize = 5;
pub const TAB_USAGE: usize = 6;
pub const TAB_ACCESS: usize = 7;
pub const TAB_PROJECT: usize = 8;

/// Параметры представления одной карточки агента.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentView {
    pub provider: ProviderId,
    pub key: String,
    pub title: String,
    pub state_label: String,
    pub state_rgb: (u8, u8, u8),
    pub detail: String,
    pub login_hint: String,
    pub available: bool,
    pub checking: bool,
    pub installing: bool,
    pub install_error: String,
}

/// Визуальное описание плашки доверия: текст, RGB-цвет и доступность кнопок.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustBadge {
    pub label: String,
    pub rgb: (u8, u8, u8),
    pub can_grant: bool,
    pub can_revoke: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRow {
    pub index: usize,
    pub name: String,
    pub agent: String,
    pub access: String,
    pub status: String,
    pub status_rgb: (u8, u8, u8),
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub id: String,
    pub task: String,
    pub status: String,
    pub status_rgb: (u8, u8, u8),
    pub mode: String,
    pub duration: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRow {
    pub provider: String,
    pub calls: String,
    pub input: String,
    pub output: String,
    pub cost: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRow {
    pub provider: String,
    pub title: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatLine {
    pub title: String,
    pub body: String,
    pub meta: String,
    pub from_user: bool,
}

const GREEN: (u8, u8, u8) = (52, 211, 153);
const CYAN: (u8, u8, u8) = (34, 211, 238);
const AMBER: (u8, u8, u8) = (251, 191, 36);
const RED: (u8, u8, u8) = (248, 113, 113);
const MUTED: (u8, u8, u8) = (139, 147, 167);
const CHECKING_AGENTS: &str = "Проверяю установленные CLI агентов…";
const LOADING_HISTORY: &str = "Загружаю историю запусков…";

fn status_rgb(status: RunStatus) -> (u8, u8, u8) {
    match status {
        RunStatus::Succeeded => GREEN,
        RunStatus::Failed => RED,
        RunStatus::Cancelled => AMBER,
        RunStatus::Running => CYAN,
        RunStatus::Pending => MUTED,
    }
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

#[derive(Debug)]
pub struct StudioViewState {
    pub project: PathBuf,
    pub trust_store_path: PathBuf,
    pub project_name: String,
    pub project_config: ProjectConfig,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    pub config_original: Option<Vec<u8>>,
    pub dirty_config: bool,
    pub trust: TrustState,

    pub tab: usize,
    pub agents: Vec<AgentView>,
    pub selected_agent: usize,
    pub prompt_text: String,
    pub chat_lines: Vec<ChatLine>,
    pub activity: Vec<String>,
    pub answer_text: String,
    pub status_text: String,
    pub busy: bool,
    pub active_run_id: Option<String>,
    pub active_purpose: Option<RunPurpose>,
    pub active_run_label: String,

    // Команда агентов
    pub team_task: String,
    pub parallel: bool,
    pub jobs: usize,
    pub merge: MergeStrategy,
    pub isolated: bool,
    pub team_lines: Vec<ChatLine>,
    pub team_steps: Vec<StepRow>,
    pub selected_step: usize,

    // История и статистика
    pub history: Vec<RunRecord>,
    pub history_all_projects: bool,
    pub history_selected: usize,
    pub usage_rows: Vec<UsageRow>,

    // Проверка доступа
    pub access_provider: usize,
    pub access_result: String,

    // Смена проекта
    pub project_input: String,
}

impl StudioViewState {
    /// Загрузить проект; при ошибке окно всё равно открывается с дефолтным конфигом.
    pub fn load_or_fallback(project: &Path, trust_store_path: PathBuf) -> Self {
        match load_bundle(project, &trust_store_path) {
            Ok(state) => state,
            Err(err) => {
                let mut state = Self::from_bundle(
                    canonical_or_self(project),
                    trust_store_path,
                    None,
                    (
                        ProjectConfig::default(),
                        BTreeMap::new(),
                        None,
                        TrustState::NotRequired,
                    ),
                );
                state.status_text = format!("Не удалось прочитать конфиг проекта: {err}");
                state
            }
        }
    }

    pub fn from_bundle(
        project: PathBuf,
        trust_store_path: PathBuf,
        project_cfg_name: Option<String>,
        bundle: ProjectBundle,
    ) -> Self {
        let (project_config, configs, config_original, trust) = bundle;
        let project_name = project_cfg_name.unwrap_or_else(|| {
            project
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| project.display().to_string())
        });
        let agents = ProviderId::ALL
            .into_iter()
            .map(|provider| AgentView {
                provider,
                key: provider.as_str().to_string(),
                title: provider.title().to_string(),
                state_label: "проверка…".to_string(),
                state_rgb: CYAN,
                detail: "Ожидание проверки версии CLI".to_string(),
                login_hint: String::new(),
                available: false,
                checking: true,
                installing: false,
                install_error: String::new(),
            })
            .collect();
        let team_steps = team_rows(&project_config);
        Self {
            project_input: project.display().to_string(),
            project,
            trust_store_path,
            project_name,
            project_config,
            configs,
            config_original,
            dirty_config: false,
            trust,
            tab: TAB_CHAT,
            agents,
            selected_agent: 0,
            prompt_text: String::new(),
            chat_lines: Vec::new(),
            activity: Vec::new(),
            answer_text: String::new(),
            status_text: CHECKING_AGENTS.to_string(),
            busy: false,
            active_run_id: None,
            active_purpose: None,
            active_run_label: String::new(),
            team_task: String::new(),
            parallel: false,
            jobs: 2,
            merge: MergeStrategy::Auto,
            isolated: false,
            team_lines: Vec::new(),
            team_steps,
            selected_step: 0,
            history: Vec::new(),
            history_all_projects: false,
            history_selected: 0,
            usage_rows: Vec::new(),
            access_provider: 0,
            access_result: String::new(),
        }
    }

    /// Перезагрузить состояние для другого каталога проекта (в простое запусков).
    pub fn reload_project(&self, project: &Path) -> Self {
        let mut next = Self::load_or_fallback(project, self.trust_store_path.clone());
        next.tab = self.tab;
        next
    }

    pub fn selected_provider(&self) -> ProviderId {
        self.agents
            .get(self.selected_agent)
            .map(|a| a.provider)
            .unwrap_or(ProviderId::Codex)
    }

    pub fn trust_badge(&self) -> TrustBadge {
        let (label, rgb, can_grant, can_revoke, detail): (&str, _, bool, bool, String) = match &self.trust {
            TrustState::NotRequired => (
                "Доверие не требуется (безопасные права)",
                GREEN,
                false,
                false,
                "Текущие разрешения проекта не требуют подтверждения. Запускать агентов можно сразу."
                    .to_string(),
            ),
            TrustState::Trusted { record } => (
                "Доверие к проекту подтверждено",
                GREEN,
                false,
                true,
                format!(
                    "Подтверждены разрешения: {}.\nПри изменении настроек доверие нужно подтвердить повторно.",
                    record.permissions.join(", ")
                ),
            ),
            TrustState::Untrusted => (
                "Проект не подтверждён — подтвердите доступ перед записью",
                AMBER,
                true,
                false,
                "В конфиге проекта есть разрешения на изменения. Доверие выдаётся до запуска и хранится локально в $VYNX_HOME/trusted_projects.json.".to_string(),
            ),
            TrustState::Changed { added, removed, .. } => (
                "Разрешения изменились — требуется повторное подтверждение",
                RED,
                true,
                true,
                format!(
                    "Добавлено: {}\nУдалено: {}\nПроверьте новые разрешения и подтвердите доступ.",
                    if added.is_empty() {
                        "нет".to_string()
                    } else {
                        added.join(", ")
                    },
                    if removed.is_empty() {
                        "нет".to_string()
                    } else {
                        removed.join(", ")
                    }
                ),
            ),
        };
        TrustBadge {
            label: label.to_string(),
            rgb,
            can_grant,
            can_revoke,
            detail,
        }
    }

    pub fn installing(&self) -> bool {
        self.agents.iter().any(|agent| agent.installing)
    }

    pub fn begin_install(&mut self, index: i32) -> Vec<ProviderId> {
        if self.busy || self.installing() {
            return Vec::new();
        }
        let mut queue = Vec::new();
        for (i, agent) in self.agents.iter_mut().enumerate() {
            if agent.checking || !(index == i as i32 || (index == -1 && !agent.available)) {
                continue;
            }
            agent.installing = true;
            agent.install_error.clear();
            queue.push(agent.provider);
        }
        queue
    }

    pub fn finish_install(&mut self, provider: ProviderId, result: Result<String, String>) {
        if let Some(agent) = self
            .agents
            .iter_mut()
            .find(|agent| agent.provider == provider)
        {
            agent.installing = false;
            self.status_text = match result {
                Ok(version) => format!("{} CLI установлен · {version}", agent.title),
                Err(message) => {
                    agent.install_error.clone_from(&message);
                    format!("{} · {message}", agent.title)
                }
            };
            self.record_activity(self.status_text.clone());
        }
    }

    pub fn mark_probing(&mut self) -> Command {
        for agent in &mut self.agents {
            agent.checking = true;
            agent.state_label = "проверка…".to_string();
            agent.state_rgb = CYAN;
        }
        self.status_text = CHECKING_AGENTS.to_string();
        Command::RefreshProbes {
            configs: self.configs.clone(),
        }
    }

    pub fn selected_default_access(&self) -> AccessMode {
        self.project_config
            .default_access
            .unwrap_or(AccessMode::ReadOnly)
    }

    pub fn model_rows(&self) -> Vec<ModelRow> {
        ProviderId::ALL
            .iter()
            .map(|provider| ModelRow {
                provider: provider.as_str().to_string(),
                title: provider.title().to_string(),
                model: self
                    .configs
                    .get(provider)
                    .and_then(|c| c.model.clone())
                    .unwrap_or_default(),
            })
            .collect()
    }

    pub fn run_rows(&self) -> Vec<RunRow> {
        self.history
            .iter()
            .map(|record| {
                let mode = if record.parallel {
                    "параллельно · worktree".to_string()
                } else if record.isolated {
                    "изолированный worktree".to_string()
                } else {
                    record.kind.label_ru().to_string()
                };
                RunRow {
                    id: short_id(&record.id),
                    task: record.task.clone(),
                    status: record.status.label_ru().to_string(),
                    status_rgb: status_rgb(record.status),
                    mode,
                    duration: record
                        .duration_ms
                        .map(format_duration)
                        .unwrap_or_else(|| "—".to_string()),
                }
            })
            .collect()
    }

    /// Сводка по токенам из загруженной истории (только реальные данные CLI).
    pub fn recompute_usage(&mut self) {
        let mut rows: BTreeMap<ProviderId, (usize, u64, u64, f64)> = BTreeMap::new();
        for record in &self.history {
            for step in &record.steps {
                if let Some(usage) = &step.usage {
                    let entry = rows.entry(step.agent).or_default();
                    entry.0 += 1;
                    entry.1 += usage.input_tokens.unwrap_or(0);
                    entry.2 += usage.output_tokens.unwrap_or(0);
                    entry.3 += usage.cost_usd.unwrap_or(0.0);
                }
            }
        }
        self.usage_rows = rows
            .into_iter()
            .map(|(provider, (calls, input, output, cost))| UsageRow {
                provider: provider.title().to_string(),
                calls: calls.to_string(),
                input: input.to_string(),
                output: output.to_string(),
                cost: format!("${cost:.4}"),
            })
            .collect();
    }

    /// Подготовить одиночный чат-запуск и вернуть команду контроллеру.
    pub fn begin_prompt(&mut self, prompt: &str) -> Result<Command, String> {
        if self.installing() {
            return Err("Дождитесь окончания установки CLI".into());
        }
        let task = prompt.trim();
        if task.is_empty() {
            return Err("Введите задачу перед отправкой".to_string());
        }
        if self.busy {
            return Err(
                "Уже есть активный запуск — дождитесь завершения или нажмите «Остановить»"
                    .to_string(),
            );
        }
        let provider = self.selected_provider();
        let access = self.selected_default_access();
        let mut spec = RunSpec::single(
            self.project.clone(),
            self.configs.clone(),
            provider,
            task.to_string(),
            access,
        );
        spec.purpose = RunPurpose::Chat;
        spec.isolated = self.isolated;
        spec.model = self
            .configs
            .get(&provider)
            .and_then(|c| c.model.clone())
            .filter(|m| !m.trim().is_empty());
        self.busy = true;
        self.prompt_text.clear();
        self.answer_text.clear();
        self.active_purpose = Some(RunPurpose::Chat);
        self.active_run_id = Some(spec.id.clone());
        self.active_run_label = format!("{} · {}", provider.title(), short_id(&spec.id));
        self.chat_lines.push(ChatLine {
            from_user: true,
            title: format!("Вы → {}", provider.title()),
            body: task.to_string(),
            meta: format!(
                "{} · {} · {}",
                access.label_ru(),
                if self.isolated {
                    "worktree"
                } else {
                    "рабочая копия"
                },
                spec.model.as_deref().unwrap_or("модель по умолчанию")
            ),
        });
        self.status_text = "Предпроверка доверия, доступности CLI и рабочей копии…".to_string();
        Ok(Command::StartRun(spec))
    }

    /// Подготовить запуск цепочки ролей (последовательно или параллельно в worktree).
    pub fn begin_team(&mut self, task: &str) -> Result<Command, String> {
        if self.installing() {
            return Err("Дождитесь окончания установки CLI".into());
        }
        let task = task.trim();
        if task.is_empty() {
            return Err("Введите задачу для команды".to_string());
        }
        if self.busy {
            return Err("Дождитесь завершения или остановите текущий запуск".to_string());
        }
        let team = self.project_config.effective_team();
        let Some(first) = team.first() else {
            return Err("Команда пуста — проверьте настройки ролей".to_string());
        };
        let provider = first.agent;
        let first_access = first.effective_access();
        let parallel = self.parallel;
        let spec = RunSpec {
            id: new_run_id(),
            purpose: RunPurpose::Team,
            project: self.project.clone(),
            configs: self.configs.clone(),
            team,
            task: task.to_string(),
            provider,
            model: self.configs.get(&provider).and_then(|c| c.model.clone()),
            access: first_access,
            isolated: parallel,
            parallel,
            jobs: self.jobs.clamp(1, 16),
            merge: self.merge,
            timeout: None,
        };
        self.team_task.clear();
        self.busy = true;
        self.active_purpose = Some(RunPurpose::Team);
        self.active_run_id = Some(spec.id.clone());
        self.active_run_label = format!(
            "Команда · {} · {}",
            short_id(&spec.id),
            if parallel {
                "параллельно"
            } else {
                "цепочка"
            }
        );
        self.team_steps = team_rows(&self.project_config);
        self.selected_step = 0;
        self.team_lines.clear();
        self.team_lines.push(ChatLine {
            from_user: true,
            title: "Вы · задача команде".to_string(),
            body: task.to_string(),
            meta: format!(
                "{} шагов{}",
                spec.team.len(),
                if parallel {
                    format!(" · параллельно · сведение {}", self.merge.as_str())
                } else {
                    String::new()
                }
            ),
        });
        self.status_text = "Предпроверка команды и рабочей копии…".to_string();
        Ok(Command::StartRun(spec))
    }

    /// Проверка реального доступа к агенту (read-only, один короткий запрос).
    pub fn begin_access_check(&mut self, provider: ProviderId) -> Result<Command, String> {
        if self.installing() {
            return Err("Дождитесь окончания установки CLI".into());
        }
        if self.busy {
            return Err("Уже выполняется запуск — подождите".to_string());
        }
        let spec = RunSpec {
            id: new_run_id(),
            purpose: RunPurpose::AccessCheck(provider),
            project: self.project.clone(),
            configs: self.configs.clone(),
            team: Vec::new(),
            task: "Reply with OK only. Do not use tools or read files.".to_string(),
            provider,
            model: self.configs.get(&provider).and_then(|c| c.model.clone()),
            access: AccessMode::ReadOnly,
            isolated: false,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            timeout: None,
        };
        self.busy = true;
        self.active_purpose = Some(RunPurpose::AccessCheck(provider));
        self.active_run_id = Some(spec.id.clone());
        self.active_run_label = format!(
            "Проверка доступа · {} · {}",
            provider.title(),
            short_id(&spec.id)
        );
        self.access_result = format!("Отправляю запрос к {} (расход квоты)…", provider.title());
        self.status_text = "Выполняется проверка доступа…".to_string();
        Ok(Command::StartRun(spec))
    }

    pub fn cancel_run(&mut self) -> Option<Command> {
        let run_id = self.active_run_id.clone()?;
        self.status_text = format!(
            "Останавливаю запуск {} и дерево его процессов…",
            short_id(&run_id)
        );
        Some(Command::CancelRun { run_id })
    }

    /// Отмена одного шага (`step` — номер с 1).
    pub fn cancel_step(&mut self, step: usize) -> Option<Command> {
        let run_id = self.active_run_id.clone()?;
        self.status_text = format!("Останавливаю шаг {} запуска {}…", step, short_id(&run_id));
        Some(Command::CancelStep { run_id, step })
    }

    pub fn toggle_parallel(&mut self) {
        self.parallel = !self.parallel;
        self.status_text = if self.parallel {
            "Параллельный режим: независимые шаги в отдельных worktree".to_string()
        } else {
            "Последовательная цепочка ролей с передачей контекста".to_string()
        };
    }

    pub fn cycle_merge(&mut self) {
        let all = MergeStrategy::ALL;
        let idx = all.iter().position(|m| *m == self.merge).unwrap_or(0);
        self.merge = all[(idx + 1) % all.len()];
        self.status_text = format!("Сведение worktree: {}", self.merge.label_ru());
    }

    pub fn toggle_isolated(&mut self) {
        self.isolated = !self.isolated;
        self.status_text = if self.isolated {
            "Одиночный запуск в изолированном worktree".to_string()
        } else {
            "Одиночный запуск в рабочей копии проекта".to_string()
        };
    }

    /// Собрать команду сохранения настроек из текущих полей редактора.
    pub fn save_settings(&mut self, models: [String; 3], default_access: AccessMode) -> Command {
        for (provider, model) in ProviderId::ALL.into_iter().zip(models) {
            let trimmed = model.trim().to_string();
            let target = self.project_config.providers.entry(provider).or_default();
            target.model = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
        }
        self.project_config.default_access = Some(default_access);
        self.dirty_config = true;
        self.status_text = "Сохраняю настройки и проверяю доверие…".to_string();
        Command::SaveConfig {
            project: self.project.clone(),
            config: self.project_config.clone(),
            expected_original: self.config_original.clone(),
        }
    }

    pub fn grant_trust(&mut self) -> Command {
        self.status_text = "Сохраняю подтверждение доверия…".to_string();
        Command::GrantTrust {
            project: self.project.clone(),
            config: self.project_config.clone(),
        }
    }

    pub fn revoke_trust(&mut self) -> Command {
        self.status_text = "Отзываю доверие к проекту…".to_string();
        Command::RevokeTrust {
            project: self.project.clone(),
        }
    }

    /// Переключить область истории (текущий проект ↔ все проекты) и перечитать.
    pub fn toggle_history_scope(&mut self) -> Command {
        self.history_all_projects = !self.history_all_projects;
        self.load_history()
    }

    /// Цикл доступов по умолчанию в редакторе настроек (без записи на диск).
    pub fn cycle_default_access(&mut self) -> AccessMode {
        let all = AccessMode::ALL;
        let current = self.selected_default_access();
        let idx = all.iter().position(|m| *m == current).unwrap_or(0);
        let next = all[(idx + 1) % all.len()];
        self.project_config.default_access = Some(next);
        self.dirty_config = true;
        self.status_text = format!("Доступ по умолчанию: {}", next.label_ru());
        next
    }

    pub fn load_history(&mut self) -> Command {
        self.status_text = LOADING_HISTORY.to_string();
        self.history_request()
    }

    /// Фоновая загрузка не должна затирать статус запуска или ошибку проекта.
    pub fn history_request(&self) -> Command {
        let project = if self.history_all_projects {
            None
        } else {
            Some(self.project.clone())
        };
        Command::LoadHistory {
            project,
            limit: 100,
        }
    }

    pub fn prune_worktrees(&self) -> Command {
        Command::PruneWorktrees
    }

    pub fn history_detail_text(&self) -> String {
        let Some(record) = self.history.get(self.history_selected) else {
            return "История пуста. Запустите задачу в разделе «Чат» или «Команда».".to_string();
        };
        let mut out = format!(
            "ID: {}\nСтатус: {} · {}\nПроект: {}\nЗадача: {}\nЗапуск: {}\nДлительность: {}\n",
            record.id,
            record.status.label_ru(),
            record.kind.label_ru(),
            record.project.path,
            record.task,
            record.started_at,
            record
                .duration_ms
                .map(format_duration)
                .unwrap_or_else(|| "—".to_string()),
        );
        if let Some(err) = &record.error {
            out.push_str(&format!("Ошибка: {err}\n"));
        }
        for step in &record.steps {
            out.push_str(&format!(
                "\n## {}. {} · {} · {}\n",
                step.index,
                step.role,
                step.agent.title(),
                step.status.label_ru()
            ));
            if let Some(resp) = &step.final_response {
                out.push_str(&format!("{resp}\n"));
            }
            if let Some(err) = &step.error {
                out.push_str(&format!("Ошибка: {err}\n"));
            }
            if let Some(hint) = &step.hint {
                out.push_str(&format!("Подсказка: {hint}\n"));
            }
            if let Some(files) = &step.changes
                && !files.is_empty()
            {
                out.push_str("Изменённые файлы: ");
                out.push_str(
                    &files
                        .iter()
                        .map(|f| f.path.clone())
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                out.push('\n');
            }
        }
        if let Some(merge) = &record.merge {
            out.push_str(&format!(
                "\nСведение: {} · {}\n",
                merge.strategy.label_ru(),
                merge.status.label_ru()
            ));
            if !merge.conflicts.is_empty() {
                out.push_str(&format!("Конфликты: {}\n", merge.conflicts.join(", ")));
            }
            if let Some(msg) = &merge.message {
                out.push_str(&format!("{msg}\n"));
            }
        }
        if let Some(changes) = &record.changes
            && !changes.is_empty()
        {
            out.push_str("\nИзменения в рабочей копии:\n");
            for change in changes {
                out.push_str(&format!("  {} {}\n", change.status, change.path));
            }
        }
        out
    }

    /// Применить событие контроллера к модели экранов.
    pub fn apply_event(&mut self, event: &AppEvent) {
        let previous = self.status_text.clone();
        match event {
            AppEvent::ProbeFinished(status) => {
                if let Some(agent) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.provider == status.provider)
                {
                    agent.checking = false;
                    agent.available = status.available;
                    agent.login_hint = status.login_hint.clone();
                    if let Some(binary) = status.binary.as_deref()
                        && vynx_agents::install::managed_binary(agent.provider).as_deref()
                            == Some(Path::new(binary))
                        && let Some(command) = vynx_agents::install::login_command(agent.provider)
                    {
                        agent.login_hint = command;
                    }
                    agent.state_label = if status.available {
                        format!(
                            "готов · {}",
                            status.version.as_deref().unwrap_or("версия ?")
                        )
                    } else {
                        "недоступен".to_string()
                    };
                    agent.state_rgb = if status.available { GREEN } else { RED };
                    agent.detail = if let Some(err) = status.error.clone() {
                        err
                    } else if let Some(warning) = status.warning.clone() {
                        warning
                    } else {
                        format!("Команда: {}", status.requested)
                    };
                    let entry = format!("{} · {}", agent.title, agent.state_label);
                    self.record_activity(entry);
                    if self.agents.iter().all(|a| !a.checking)
                        && self.status_text == CHECKING_AGENTS
                    {
                        let ready = self.agents.iter().filter(|a| a.available).count();
                        self.status_text =
                            format!("Доступно агентов: {ready} из {}", self.agents.len());
                    }
                }
            }
            AppEvent::RunPrepared { run_id } if self.is_active(run_id) => {
                self.status_text = "Запуск подготовлен, агент начинает работу…".to_string();
            }
            AppEvent::StepStarted { run_id, index } if self.is_active(run_id) => {
                self.status_text = format!("Выполняется шаг {}…", index + 1);
                if self.active_purpose == Some(RunPurpose::Team)
                    && let Some(step) = self.team_steps.get_mut(*index)
                {
                    step.status = "выполняется".to_string();
                    step.status_rgb = CYAN;
                }
            }
            AppEvent::RunEvent { run_id, event: ev } if self.is_active(run_id) => {
                self.status_text = match ev {
                    RunEvent::Agent {
                        event: AgentEvent::Progress { message },
                        ..
                    } => message.trim().to_string(),
                    RunEvent::Agent {
                        event: AgentEvent::Error { message },
                        ..
                    } => {
                        format!("Предупреждение: {}", message.trim())
                    }
                    RunEvent::Stderr { line, .. } => line.trim().to_string(),
                };
            }
            AppEvent::StepFinished { run_id, step } if self.is_active(run_id) => {
                if self.active_purpose == Some(RunPurpose::Team)
                    && let Some(row) = self.team_steps.get_mut(step.index.saturating_sub(1))
                {
                    row.status = step.status.label_ru().to_string();
                    row.status_rgb = status_rgb(step.status);
                    if let Some(resp) = &step.final_response {
                        row.answer.clone_from(resp);
                    } else if let Some(err) = &step.error {
                        row.answer.clone_from(err);
                    }
                    self.team_lines.push(ChatLine {
                        from_user: false,
                        title: format!("{}. {} · {}", step.index, step.role, step.agent.title()),
                        body: step
                            .final_response
                            .clone()
                            .or_else(|| step.error.clone())
                            .unwrap_or_else(|| step.status.label_ru().to_string()),
                        meta: step
                            .duration_ms
                            .map(format_duration)
                            .unwrap_or_else(|| step.status.label_ru().to_string()),
                    });
                }
                if self.active_purpose == Some(RunPurpose::Chat)
                    && let Some(resp) = step
                        .final_response
                        .as_ref()
                        .filter(|r| !r.trim().is_empty())
                {
                    self.answer_text.clone_from(resp);
                }
            }
            AppEvent::RunCompleted {
                run_id,
                record,
                exec_error,
            } if self.is_active(run_id) => {
                self.busy = false;
                self.active_run_id = None;
                let label = format!("{} · {}", record.status.label_ru(), short_id(&record.id));
                self.active_run_label = label.clone();
                if let Some(err) = exec_error.as_ref().or(record.error.as_ref()) {
                    self.status_text = format!("{label}: {err}");
                } else {
                    self.status_text = label;
                }
                match self.active_purpose.clone() {
                    Some(RunPurpose::Chat) => {
                        let body = if let Some(err) = exec_error.as_ref().or(record.error.as_ref())
                        {
                            format!("{}\n\n{}", self.answer_text, err)
                        } else if let Some(step) = record.steps.last() {
                            step.final_response
                                .clone()
                                .or_else(|| step.error.clone())
                                .unwrap_or_else(|| record.status.label_ru().to_string())
                        } else {
                            record.status.label_ru().to_string()
                        };
                        self.answer_text.clone_from(&body);
                        self.chat_lines.push(ChatLine {
                            from_user: false,
                            title: record
                                .steps
                                .last()
                                .map(|s| s.agent.title())
                                .unwrap_or("Ответ агента")
                                .to_string(),
                            body,
                            meta: record
                                .steps
                                .last()
                                .and_then(|s| s.duration_ms)
                                .map(format_duration)
                                .unwrap_or_default(),
                        });
                    }
                    Some(RunPurpose::AccessCheck(provider)) => {
                        let answer = record
                            .steps
                            .last()
                            .and_then(|s| s.final_response.clone())
                            .unwrap_or_else(|| record.status.label_ru().to_string());
                        self.access_result = format!(
                            "{} · {}\n{}",
                            provider.title(),
                            record.status.label_ru(),
                            answer
                        );
                    }
                    Some(RunPurpose::Team) | None => {
                        if let Some(err) = exec_error.as_ref().or(record.error.as_ref()) {
                            self.team_lines.push(ChatLine {
                                from_user: false,
                                title: "Ошибка запуска".to_string(),
                                body: err.clone(),
                                meta: String::new(),
                            });
                        }
                    }
                }
                self.active_purpose = None;
            }
            AppEvent::TrustUpdated { project, outcome } if project == &self.project => {
                match outcome {
                    Ok(change) => {
                        self.trust = change.state.clone();
                        self.status_text = change.message.clone();
                    }
                    Err(err) => self.status_text = format!("Ошибка изменения доверия: {err}"),
                }
            }
            AppEvent::ConfigSaved { project, outcome } if project == &self.project => match outcome
            {
                Ok(saved) => {
                    self.project_config = saved.config.clone();
                    self.configs = saved.configs.clone();
                    self.config_original = saved.original.clone();
                    self.trust = saved.trust_state.clone();
                    self.dirty_config = false;
                    self.team_steps = team_rows(&self.project_config);
                    self.status_text = if self.trust.allowed() {
                        "Настройки сохранены в .vynx/config.json".to_string()
                    } else {
                        "Настройки сохранены. Новые разрешения требуют доверия — подтвердите доступ в разделе «Доверие проекту»."
                            .to_string()
                    };
                }
                Err(err) => self.status_text = format!("Не удалось сохранить настройки: {err}"),
            },
            AppEvent::HistoryLoaded { project, outcome } => {
                let matches_scope = match project {
                    Some(p) => !self.history_all_projects && p == &self.project,
                    None => self.history_all_projects,
                };
                if matches_scope {
                    match outcome {
                        Ok(records) => {
                            self.history = records.clone();
                            if self.history_selected >= self.history.len() {
                                self.history_selected = self.history.len().saturating_sub(1);
                            }
                            self.recompute_usage();
                            if self.status_text == LOADING_HISTORY {
                                self.status_text =
                                    format!("Запусков в истории: {}", self.history.len());
                            }
                        }
                        Err(err) => {
                            self.status_text = format!("Не удалось прочитать историю: {err}")
                        }
                    }
                }
            }
            AppEvent::WorktreesPruned { outcome } => match outcome {
                Ok(report) => {
                    self.status_text = format!(
                        "Очистка worktree: удалено {} копий, {} веток",
                        report.removed.len(),
                        report.removed_branches.len()
                    );
                }
                Err(err) => self.status_text = format!("Ошибка очистки worktree: {err}"),
            },
            _ => {}
        }
        if previous != self.status_text && !matches!(event, AppEvent::ProbeFinished(_)) {
            self.record_activity(self.status_text.clone());
        }
    }

    fn record_activity(&mut self, text: String) {
        let text: String = text.chars().take(512).collect();
        if text.is_empty() || self.activity.last() == Some(&text) {
            return;
        }
        if self.activity.len() == 40 {
            self.activity.remove(0);
        }
        self.activity.push(text);
    }

    /// Текст ленты чата для отображения в `Text` (с разделителями).
    pub fn chat_log_text(&self) -> String {
        render_lines(&self.chat_lines)
    }

    pub fn team_log_text(&self) -> String {
        render_lines(&self.team_lines)
    }

    fn is_active(&self, run_id: &str) -> bool {
        self.active_run_id.as_deref() == Some(run_id)
    }
}

fn render_lines(lines: &[ChatLine]) -> String {
    if lines.is_empty() {
        return "Пока нет сообщений.".to_string();
    }
    lines
        .iter()
        .map(|line| {
            let mut out = format!("{}\n", line.title);
            if !line.meta.is_empty() {
                out.push_str(&format!("  {}\n", line.meta));
            }
            out.push_str(&line.body);
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n────────────────────\n\n")
}

fn team_rows(config: &ProjectConfig) -> Vec<StepRow> {
    config
        .effective_team()
        .iter()
        .enumerate()
        .map(|(idx, step)| StepRow {
            index: idx + 1,
            name: step.effective_name(),
            agent: step.agent.title().to_string(),
            access: step.effective_access().label_ru().to_string(),
            status: "ожидает".to_string(),
            status_rgb: MUTED,
            answer: String::new(),
        })
        .collect()
}

fn load_bundle(project: &Path, trust_store_path: &Path) -> Result<StudioViewState, String> {
    let canonical = vynx_app::helpers::canonical_project(project).map_err(|e| e.to_string())?;
    let bundle =
        ops::load_project_bundle(&canonical, trust_store_path).map_err(|e| e.to_string())?;
    let name = bundle.0.name.clone().filter(|n| !n.trim().is_empty());
    Ok(StudioViewState::from_bundle(
        canonical,
        trust_store_path.to_path_buf(),
        name,
        bundle,
    ))
}

fn canonical_or_self(project: &Path) -> PathBuf {
    vynx_app::helpers::canonical_project(project).unwrap_or_else(|_| project.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vynx_app::TrustChange;
    use vynx_core::RunKind;
    use vynx_core::config::save_project_config;
    use vynx_core::trust;
    use vynx_core::worktree::PruneReport;

    fn empty_state() -> StudioViewState {
        let dir = PathBuf::from("C:/vynx-demo-project");
        StudioViewState::from_bundle(
            dir.clone(),
            dir.join("trust.json"),
            None,
            (
                ProjectConfig::default(),
                BTreeMap::new(),
                None,
                TrustState::NotRequired,
            ),
        )
    }

    #[test]
    fn install_queue_skips_available_agents_and_guards_running_tasks() {
        let mut state = empty_state();
        assert!(state.begin_install(-1).is_empty());
        for agent in &mut state.agents {
            agent.checking = false;
        }
        state.agents[0].available = true;
        assert!(state.begin_install(20).is_empty());
        assert_eq!(
            state.begin_install(-1),
            [ProviderId::Gemini, ProviderId::Opencode]
        );
        assert!(state.begin_install(1).is_empty());
        assert!(state.begin_prompt("тест").is_err());
        state.finish_install(ProviderId::Gemini, Err("ошибка сети".into()));
        assert!(state.installing());
        assert_eq!(state.agents[1].install_error, "ошибка сети");
        state.finish_install(ProviderId::Opencode, Ok("2.0.0".into()));
        assert!(!state.installing());
        assert_eq!(state.begin_install(0), [ProviderId::Codex]);
        state.finish_install(ProviderId::Codex, Err("обновление прервано".into()));
        assert!(state.agents[0].available);
        state.begin_prompt("тест").unwrap();
        assert!(state.begin_install(2).is_empty());
    }

    #[test]
    fn background_history_preserves_status_and_ignores_stale_scope() {
        let mut state = empty_state();
        state.status_text = "Задача завершена".into();
        let Command::LoadHistory { project, .. } = state.history_request() else {
            panic!("ожидалась загрузка истории");
        };
        assert_eq!(project.as_ref(), Some(&state.project));
        assert_eq!(state.status_text, "Задача завершена");
        state.toggle_history_scope();
        state.apply_event(&AppEvent::HistoryLoaded {
            project,
            outcome: Err("Ответ из предыдущей области".into()),
        });
        assert_eq!(state.status_text, LOADING_HISTORY);
        state.apply_event(&AppEvent::HistoryLoaded {
            project: None,
            outcome: Ok(vec![]),
        });
        assert_eq!(state.status_text, "Запусков в истории: 0");
    }

    #[test]
    fn activity_limits_entries_and_chat_keeps_sender() {
        let mut state = empty_state();
        assert!(state.chat_lines.is_empty());
        state.answer_text = "Старый ответ".into();
        state.begin_prompt("Изучи проект").unwrap();
        assert!(state.chat_lines[0].from_user);
        assert!(state.answer_text.is_empty());
        for i in 0..45 {
            state.record_activity(format!("Шаг {i}"));
        }
        state.record_activity("Шаг 44".into());
        assert_eq!(state.activity.len(), 40);
        assert_eq!(state.activity[0], "Шаг 5");
        state.record_activity("я".repeat(600));
        assert_eq!(state.activity.last().unwrap().chars().count(), 512);
    }

    #[test]
    fn fallback_load_keeps_window_usable_and_reports_error() {
        let root = std::env::temp_dir().join(format!("vynx-studio-state-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file_path = root.join("not-a-dir");
        std::fs::write(&file_path, b"file").unwrap();
        let state = StudioViewState::load_or_fallback(&file_path, root.join("trust.json"));
        assert!(state.status_text.contains("Не удалось прочитать конфиг"));
        assert_eq!(state.agents.len(), 3);
        assert_eq!(state.team_steps.len(), 3);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn chat_and_team_and_access_commands() {
        let mut state = empty_state();
        assert_eq!(state.selected_provider(), ProviderId::Codex);
        state.selected_agent = 1;
        assert_eq!(state.selected_provider(), ProviderId::Gemini);
        assert!(state.begin_prompt("   ").is_err());

        let cmd = state.begin_prompt("  Опиши структуру проекта  ").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("ожидался StartRun");
        };
        assert_eq!(spec.purpose, RunPurpose::Chat);
        assert_eq!(spec.provider, ProviderId::Gemini);
        assert_eq!(spec.task, "Опиши структуру проекта");
        assert!(state.busy);
        assert!(state.prompt_text.is_empty());
        assert!(state.begin_prompt("вторая").is_err());

        state.apply_event(&AppEvent::RunEvent {
            run_id: spec.id.clone(),
            event: RunEvent::Agent {
                provider: ProviderId::Gemini,
                event: AgentEvent::progress("читаю Cargo.toml"),
            },
        });
        assert_eq!(state.status_text, "читаю Cargo.toml");

        state.apply_event(&AppEvent::RunPrepared {
            run_id: "other".to_string(),
        });
        assert_eq!(state.status_text, "читаю Cargo.toml");

        state.apply_event(&AppEvent::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(RunRecord::new_pending(
                spec.id.clone(),
                RunKind::Single,
                "Опиши структуру проекта".to_string(),
                vynx_core::ProjectRef {
                    path: state.project.display().to_string(),
                    name: "demo".to_string(),
                },
                None,
                Vec::new(),
            )),
            exec_error: Some("preflight failed".to_string()),
        });
        assert!(!state.busy);
        assert!(state.active_run_id.is_none());
        assert!(state.status_text.contains("preflight failed"));
        assert!(state.chat_log_text().contains("preflight failed"));

        state.toggle_parallel();
        assert!(state.parallel);
        state.cycle_merge();
        assert_eq!(state.merge, MergeStrategy::Manual);
        let cmd = state.begin_team("Сделать ревью").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("ожидался StartRun")
        };
        assert_eq!(spec.purpose, RunPurpose::Team);
        assert!(spec.parallel && spec.isolated);
        assert_eq!(spec.merge, MergeStrategy::Manual);
        assert_eq!(spec.team.len(), 3);
        state.apply_event(&AppEvent::StepStarted {
            run_id: spec.id.clone(),
            index: 0,
        });
        assert_eq!(state.team_steps[0].status, "выполняется");
        assert!(matches!(
            state.cancel_step(1),
            Some(Command::CancelStep { step: 1, .. })
        ));
        state.apply_event(&AppEvent::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(RunRecord::new_pending(
                spec.id.clone(),
                RunKind::Team,
                "Сделать ревью".to_string(),
                vynx_core::ProjectRef {
                    path: String::new(),
                    name: "demo".to_string(),
                },
                None,
                Vec::new(),
            )),
            exec_error: None,
        });

        let cmd = state.begin_access_check(ProviderId::Opencode).unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("ожидался StartRun")
        };
        assert_eq!(spec.purpose, RunPurpose::AccessCheck(ProviderId::Opencode));
        assert_eq!(spec.access, AccessMode::ReadOnly);
        assert!(state.access_result.contains("OpenCode"));
    }

    #[test]
    fn trust_settings_history_usage_and_probes() {
        let mut state = empty_state();
        for (trust_state, can_grant, can_revoke) in [
            (TrustState::NotRequired, false, false),
            (TrustState::Untrusted, true, false),
        ] {
            state.trust = trust_state;
            let badge = state.trust_badge();
            assert_eq!((badge.can_grant, badge.can_revoke), (can_grant, can_revoke));
        }
        state.apply_event(&AppEvent::TrustUpdated {
            project: state.project.clone(),
            outcome: Ok(TrustChange {
                state: TrustState::NotRequired,
                message: "ОК".to_string(),
                removed: false,
            }),
        });
        assert_eq!(
            state.trust_badge().label,
            "Доверие не требуется (безопасные права)"
        );

        let cmd = state.save_settings(
            ["gpt-5".to_string(), "gemini-2.5".to_string(), String::new()],
            AccessMode::WorkspaceWrite,
        );
        let Command::SaveConfig { config, .. } = cmd else {
            panic!("ожидался SaveConfig")
        };
        assert_eq!(config.default_access, Some(AccessMode::WorkspaceWrite));
        assert_eq!(
            config.providers[&ProviderId::Codex].model.as_deref(),
            Some("gpt-5")
        );
        assert!(state.dirty_config);

        state.apply_event(&AppEvent::ConfigSaved {
            project: state.project.clone(),
            outcome: Ok(vynx_app::SavedConfig {
                config: config.clone(),
                original: None,
                configs: BTreeMap::new(),
                trust_state: TrustState::Trusted {
                    record: trust::TrustRecord {
                        trusted_at: "now".to_string(),
                        fingerprint: "abc".to_string(),
                        permissions: vec!["workspace-write".to_string()],
                    },
                },
            }),
        });
        assert!(!state.dirty_config);
        assert!(state.trust_badge().can_revoke);

        let mut record = RunRecord::new_pending(
            "run-1".to_string(),
            RunKind::Single,
            "задача".to_string(),
            vynx_core::ProjectRef {
                path: String::new(),
                name: "demo".to_string(),
            },
            None,
            Vec::new(),
        );
        record.status = RunStatus::Succeeded;
        record.duration_ms = Some(1500);
        let mut step = vynx_core::StepRecord::new_pending(
            1,
            "задача",
            ProviderId::Codex,
            AccessMode::ReadOnly,
            None,
        );
        step.status = RunStatus::Succeeded;
        step.final_response = Some("готово".to_string());
        step.usage = Some(vynx_core::Usage {
            input_tokens: Some(100),
            output_tokens: Some(50),
            cost_usd: Some(0.01),
            ..Default::default()
        });
        record.steps.push(step);
        state.apply_event(&AppEvent::HistoryLoaded {
            project: Some(state.project.clone()),
            outcome: Ok(vec![record]),
        });
        assert_eq!(state.run_rows().len(), 1);
        assert_eq!(state.usage_rows.len(), 1);
        assert_eq!(state.usage_rows[0].input, "100");
        assert!(state.history_detail_text().contains("готово"));

        state.apply_event(&AppEvent::WorktreesPruned {
            outcome: Ok(PruneReport {
                removed: vec![PathBuf::from("a")],
                removed_branches: vec!["b".to_string()],
                pruned_repos: Vec::new(),
                errors: Vec::new(),
            }),
        });
        assert!(state.status_text.contains("удалено 1 копий"));
        assert!(matches!(state.prune_worktrees(), Command::PruneWorktrees));

        let status = vynx_agents::ProviderStatus {
            provider: ProviderId::Gemini,
            requested: "gemini".to_string(),
            binary: Some("gemini".to_string()),
            available: true,
            version: Some("gemini 1.0".to_string()),
            error: None,
            login_hint: "войти через Google".to_string(),
            warning: None,
        };
        state.apply_event(&AppEvent::ProbeFinished(Box::new(status)));
        assert_eq!(state.agents[1].state_label, "готов · gemini 1.0");
        assert!(state.agents[1].available);
    }

    #[test]
    fn project_config_roundtrip_and_trust_gate() {
        let root = std::env::temp_dir().join(format!("vynx-studio-cfg-{}", std::process::id()));
        let project = root.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let cfg = ProjectConfig {
            default_access: Some(AccessMode::WorkspaceWrite),
            ..Default::default()
        };
        save_project_config(&project, &cfg).unwrap();
        let mut state = StudioViewState::load_or_fallback(&project, root.join("trust.json"));
        assert!(!state.trust.allowed());
        assert!(state.trust_badge().can_grant);
        assert!(state.begin_prompt("тест").is_ok());
        let cmd = state.grant_trust();
        let Command::GrantTrust { config, .. } = cmd else {
            panic!("ожидался GrantTrust")
        };
        assert_eq!(config.default_access, Some(AccessMode::WorkspaceWrite));
        assert!(matches!(state.revoke_trust(), Command::RevokeTrust { .. }));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn editor_cycles_scope_isolation_and_project_reload() {
        let root = std::env::temp_dir().join(format!("vynx-studio-reload-{}", std::process::id()));
        let project_a = root.join("a");
        let project_b = root.join("b");
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();
        let mut state = StudioViewState::load_or_fallback(&project_a, root.join("trust.json"));

        assert_eq!(state.selected_default_access(), AccessMode::ReadOnly);
        assert_eq!(state.cycle_default_access(), AccessMode::WorkspaceWrite);
        assert!(state.dirty_config);
        assert_eq!(state.cycle_default_access(), AccessMode::FullAccess);
        assert_eq!(state.cycle_default_access(), AccessMode::ReadOnly);
        assert_eq!(state.model_rows().len(), 3);

        assert!(!state.isolated);
        state.toggle_isolated();
        assert!(state.isolated);
        assert!(state.status_text.contains("worktree"));

        assert!(!state.history_all_projects);
        let cmd = state.toggle_history_scope();
        assert!(state.history_all_projects);
        let Command::LoadHistory { project, limit } = cmd else {
            panic!("ожидался LoadHistory");
        };
        assert!(project.is_none());
        assert_eq!(limit, 100);
        let cmd = state.toggle_history_scope();
        let Command::LoadHistory {
            project: Some(p), ..
        } = cmd
        else {
            panic!("ожидался LoadHistory своего проекта");
        };
        assert_eq!(p, state.project);

        // Событие из другой области истории не перезаписывает текущий список.
        state.apply_event(&AppEvent::HistoryLoaded {
            project: None,
            outcome: Ok(vec![RunRecord::new_pending(
                "other".to_string(),
                RunKind::Single,
                "чужой проект".to_string(),
                vynx_core::ProjectRef {
                    path: String::new(),
                    name: "other".to_string(),
                },
                None,
                Vec::new(),
            )]),
        });
        assert!(state.run_rows().is_empty());

        let cmd = state.begin_prompt("задача").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("ожидался StartRun")
        };
        assert!(spec.isolated);
        assert!(matches!(
            state.cancel_run(),
            Some(Command::CancelRun { .. })
        ));
        assert!(state.status_text.contains("Останавливаю запуск"));

        state.tab = TAB_HISTORY;
        let reloaded = state.reload_project(&project_b);
        assert_eq!(reloaded.project, canonical_or_self(&project_b));
        assert_eq!(reloaded.tab, TAB_HISTORY);
        assert_eq!(
            reloaded.project_input,
            reloaded.project.display().to_string()
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn event_paths_cover_chat_team_access_and_trust_badges() {
        let mut state = empty_state();

        // Trusted / Changed плашки доверия.
        state.trust = TrustState::Trusted {
            record: trust::TrustRecord {
                trusted_at: "now".to_string(),
                fingerprint: "abc".to_string(),
                permissions: vec!["workspace-write".to_string()],
            },
        };
        let badge = state.trust_badge();
        assert!(badge.can_revoke && !badge.can_grant);
        assert!(badge.detail.contains("workspace-write"));

        state.trust = TrustState::Changed {
            record: trust::TrustRecord {
                trusted_at: "now".to_string(),
                fingerprint: "abc".to_string(),
                permissions: vec!["full-access".to_string()],
            },
            added: vec!["full-access".to_string()],
            removed: Vec::new(),
        };
        let badge = state.trust_badge();
        assert!(badge.can_grant && badge.can_revoke);
        assert!(badge.detail.contains("Добавлено: full-access"));
        assert!(badge.detail.contains("Удалено: нет"));

        // Успешный чат-запуск с ответом агента.
        let cmd = state.begin_prompt("что в проекте").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("ожидался StartRun")
        };
        let mut step = vynx_core::StepRecord::new_pending(
            1,
            "что в проекте",
            ProviderId::Codex,
            AccessMode::ReadOnly,
            None,
        );
        step.status = RunStatus::Succeeded;
        step.final_response = Some("три крейта".to_string());
        state.apply_event(&AppEvent::StepFinished {
            run_id: spec.id.clone(),
            step: Box::new(step.clone()),
        });
        assert_eq!(state.answer_text, "три крейта");
        let mut record = RunRecord::new_pending(
            spec.id.clone(),
            RunKind::Single,
            "что в проекте".to_string(),
            vynx_core::ProjectRef {
                path: String::new(),
                name: "demo".to_string(),
            },
            None,
            vec![step],
        );
        record.status = RunStatus::Succeeded;
        state.apply_event(&AppEvent::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(record),
            exec_error: None,
        });
        assert!(!state.busy);
        assert!(state.chat_log_text().contains("три крейта"));
        assert!(state.status_text.contains("успешно"));

        // Проверка доступа завершается текстом ответа.
        let cmd = state.begin_access_check(ProviderId::Gemini).unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("ожидался StartRun")
        };
        let mut step = vynx_core::StepRecord::new_pending(
            1,
            "access",
            ProviderId::Gemini,
            AccessMode::ReadOnly,
            None,
        );
        step.final_response = Some("OK".to_string());
        let mut record = RunRecord::new_pending(
            spec.id.clone(),
            RunKind::Single,
            "access".to_string(),
            vynx_core::ProjectRef {
                path: String::new(),
                name: "demo".to_string(),
            },
            None,
            vec![step],
        );
        record.status = RunStatus::Succeeded;
        state.apply_event(&AppEvent::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(record),
            exec_error: None,
        });
        assert!(state.access_result.contains("Gemini"));
        assert!(state.access_result.contains("OK"));
    }
}
