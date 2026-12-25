use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use vynx_core::{AccessMode, MergeStrategy, ProviderId};

#[derive(Debug, Parser)]
#[command(
    name = "vynx",
    version,
    about = "VYNX — один терминал для Codex, Gemini и OpenCode",
    long_about = "VYNX запускает установленные официальные CLI агентов (Codex, Gemini, OpenCode) \
                  из одного места: проверяет доступность, запускает задачи и цепочки ролей, \
                  сохраняет историю и список изменённых файлов. VYNX не хранит логины и токены \
                  и не работает с API провайдеров напрямую.",
    propagate_version = true,
    arg_required_else_help = true,
    subcommand_required = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Интерактивный TUI в Ratatui (`--classic` — построчное меню)
    Menu {
        /// Классическое построчное меню без TUI (стрелочное не используется)
        #[arg(long)]
        classic: bool,
    },
    /// Настроить модели и роли проекта (`--classic` — построчный ввод)
    Setup {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Классический построчный ввод настроек
        #[arg(long)]
        classic: bool,
    },
    /// Статистика токенов по истории проекта
    Usage {
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    /// Проверить, установлены ли Codex, Gemini и OpenCode и запускаются ли они
    Doctor(DoctorArgs),
    /// Показать найденных агентов и статус запуска
    #[command(visible_alias = "agents")]
    Providers(ProvidersArgs),
    /// Создать настройки VYNX для выбранного проекта
    Init(InitArgs),
    /// Запустить одного агента с задачей
    Run(RunArgs),
    /// Цепочка агентов по ролям (planner → builder → reviewer → ...)
    Team(TeamArgs),
    /// Показать историю запусков или подробности одного запуска
    History(HistoryArgs),
    /// Проверить, подтвердить или отозвать доверие к локальной конфигурации проекта
    Trust(TrustArgs),
    /// Изолированные worktree: очистка копий от прерванных запусков
    Worktrees(WorktreesArgs),
}

#[derive(Debug, Args)]
pub struct WorktreesArgs {
    #[command(subcommand)]
    pub command: WorktreesCommand,
}

#[derive(Debug, Subcommand)]
pub enum WorktreesCommand {
    /// Удалить worktree завершённых и пропавших запусков (ветки manual/conflict сохраняются)
    Prune(WorktreesPruneArgs),
}

#[derive(Debug, Args)]
pub struct WorktreesPruneArgs {
    /// Вывести отчёт в JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct TrustArgs {
    /// Папка проекта
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    /// Показать список доверенных проектов
    #[arg(long, conflicts_with_all = ["grant", "revoke"])]
    pub list: bool,
    /// Подтвердить доверие к проекту с текущими разрешениями
    #[arg(long, conflicts_with = "revoke")]
    pub grant: bool,
    /// Отозвать доверие к проекту
    #[arg(long)]
    pub revoke: bool,
    /// Вывести результат в JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Учесть настройки проекта из <PATH>/.vynx/config.json
    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,
    /// Вывести статусы агентов в JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ProvidersArgs {
    /// Учесть настройки проекта из <PATH>/.vynx/config.json
    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,
    /// Вывести статусы агентов в JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Папка проекта
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    /// Перезаписать существующие настройки проекта
    #[arg(long)]
    pub force: bool,
}

/// Текст задачи: позиционный аргумент, --prompt, --task-file или stdin.
#[derive(Debug, Args)]
pub struct TaskInput {
    /// Текст задачи (альтернатива: --prompt, --task-file или stdin)
    #[arg(value_name = "TASK", conflicts_with_all = ["prompt", "task_file"])]
    pub task: Option<String>,
    /// Текст задачи одним аргументом
    #[arg(long, value_name = "TEXT", conflicts_with = "task_file")]
    pub prompt: Option<String>,
    /// Файл с текстом задачи в UTF-8 (альтернатива длинному аргументу)
    #[arg(long, value_name = "FILE", conflicts_with = "prompt")]
    pub task_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum AgentArg {
    Codex,
    Gemini,
    Opencode,
}

impl From<AgentArg> for ProviderId {
    fn from(value: AgentArg) -> Self {
        match value {
            AgentArg::Codex => ProviderId::Codex,
            AgentArg::Gemini => ProviderId::Gemini,
            AgentArg::Opencode => ProviderId::Opencode,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum MergeArg {
    /// Автоматически вливать ветки шагов в текущую ветку проекта
    Auto,
    /// Оставить ветки шагов для ручного слияния или cherry-pick
    Manual,
    /// Не сводить и не сохранять изменения шагов
    None,
}

impl From<MergeArg> for MergeStrategy {
    fn from(value: MergeArg) -> Self {
        match value {
            MergeArg::Auto => MergeStrategy::Auto,
            MergeArg::Manual => MergeStrategy::Manual,
            MergeArg::None => MergeStrategy::None,
        }
    }
}

fn parse_jobs(raw: &str) -> Result<usize, String> {
    let n: usize = raw
        .parse()
        .map_err(|_| format!("--jobs ожидает число от 1 до 16, получено: {raw}"))?;
    if (1..=16).contains(&n) {
        Ok(n)
    } else {
        Err(format!("--jobs ожидает число от 1 до 16, получено: {raw}"))
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum AccessArg {
    /// Только чтение: агент изучает проект и не меняет файлы
    ReadOnly,
    /// Изменения в проекте по правилам самого CLI
    WorkspaceWrite,
    /// Полный доступ: команды и правки без подтверждений (осознанно!)
    FullAccess,
}

impl From<AccessArg> for AccessMode {
    fn from(value: AccessArg) -> Self {
        match value {
            AccessArg::ReadOnly => AccessMode::ReadOnly,
            AccessArg::WorkspaceWrite => AccessMode::WorkspaceWrite,
            AccessArg::FullAccess => AccessMode::FullAccess,
        }
    }
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Какой агент запустить
    #[arg(long, value_enum)]
    pub agent: AgentArg,
    /// Папка проекта
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    #[command(flatten)]
    pub input: TaskInput,
    /// Режим доступа (по умолчанию из конфига проекта или read-only)
    #[arg(long, value_enum)]
    pub access: Option<AccessArg>,
    /// Модель для агента (перекрывает model из конфига)
    #[arg(long, value_name = "MODEL")]
    pub model: Option<String>,
    /// Лимит времени на выполнение шага в секундах (перекрывает timeout_secs из конфига; по умолчанию 600)
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
    /// Режим совместимости: принимать обычный текст stdout как ответ, если CLI не вывел структурированный JSON
    #[arg(long)]
    pub plain_text: bool,
    /// Выполнить агента в изолированном git worktree (нужен чистый репозиторий)
    #[arg(long)]
    pub isolated: bool,
    /// Что делать с изменениями worktree: auto, manual или none (только с --isolated)
    #[arg(long, value_enum, requires = "isolated")]
    pub merge: Option<MergeArg>,
    /// Вывести итоговую запись запуска в JSON (ход работы не печатается)
    #[arg(long)]
    pub json: bool,
    /// Не показывать ход работы, оставить только итог
    #[arg(long, short)]
    pub quiet: bool,
}

#[derive(Debug, Args)]
pub struct TeamArgs {
    #[command(subcommand)]
    pub command: TeamCommand,
}

#[derive(Debug, Subcommand)]
pub enum TeamCommand {
    /// Запустить цепочку агентов по ролям из .vynx/config.json
    Run(TeamRunArgs),
}

#[derive(Debug, Args)]
pub struct TeamRunArgs {
    /// Папка проекта
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    #[command(flatten)]
    pub input: TaskInput,
    /// Показать план команды и доступность агентов, не запуская их
    #[arg(long)]
    pub plan: bool,
    /// Лимит времени на каждый шаг в секундах (перекрывает timeout_secs из конфига; по умолчанию 600)
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
    /// Режим совместимости: принимать обычный текст stdout как ответ, если CLI не вывел структурированный JSON
    #[arg(long)]
    pub plain_text: bool,
    /// Запустить независимые шаги параллельно, каждый в своём git worktree
    #[arg(long)]
    pub parallel: bool,
    /// Максимум одновременно выполняемых шагов в параллельном режиме (по умолчанию 2)
    #[arg(
        long,
        value_name = "N",
        value_parser = parse_jobs,
        requires = "parallel"
    )]
    pub jobs: Option<usize>,
    /// Что делать с изменениями worktree: auto, manual или none (только с --parallel)
    #[arg(long, value_enum, requires = "parallel")]
    pub merge: Option<MergeArg>,
    /// Вывести итоговую запись запуска в JSON (ход работы не печатается)
    #[arg(long)]
    pub json: bool,
    /// Не показывать ход работы, оставить только итог
    #[arg(long, short)]
    pub quiet: bool,
}

#[derive(Debug, Args)]
pub struct HistoryArgs {
    #[command(subcommand)]
    pub command: Option<HistoryCommand>,
    #[command(flatten)]
    pub list: HistoryListArgs,
}

#[derive(Debug, Args)]
pub struct HistoryListArgs {
    /// Показать только запуски этого проекта
    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,
    /// Сколько последних запусков показать
    #[arg(long, value_name = "N", default_value_t = 20)]
    pub limit: usize,
    /// Вывести список в JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Показать один запуск подробно: шаги, ответы, файлы, логи
    Show(HistoryShowArgs),
}

#[derive(Debug, Args)]
pub struct HistoryShowArgs {
    /// Идентификатор запуска (например, 20261225-143012-a1b2c3)
    pub id: String,
    /// Вывести запись запуска в JSON
    #[arg(long)]
    pub json: bool,
    /// Вывести только итоговый текст последнего ответа (удобно для конвейеров)
    #[arg(long = "final", conflicts_with = "json")]
    pub final_only: bool,
    /// Показать сохранённые diff шагов (для запусков в worktree)
    #[arg(long)]
    pub diff: bool,
}
