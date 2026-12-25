use std::path::Path;

use thiserror::Error;
use vynx_core::{AccessMode, ProviderId};

use crate::parser::OutputParser;

/// Ошибка адаптера или запуска агента.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("агент «{provider}» не найден: {reason}")]
    NotFound {
        provider: ProviderId,
        reason: String,
    },

    #[error("не удалось запустить агента «{provider}» ({program}): {reason}")]
    Spawn {
        provider: ProviderId,
        program: String,
        reason: String,
    },

    #[error("ошибка адаптера «{provider}»: {reason}")]
    Adapter {
        provider: ProviderId,
        reason: String,
    },
}

/// Всё, что нужно адаптеру, чтобы собрать командную строку агента.
#[derive(Debug, Clone, Copy)]
pub struct InvocationContext<'a> {
    /// Папка проекта; становится рабочим каталогом дочернего процесса.
    pub project: &'a Path,
    /// Текст задания. Передаётся через stdin или как значение одного аргумента,
    /// чтобы не мог быть истолкован как флаг.
    pub prompt: &'a str,
    /// Режим доступа, который адаптер переводит в родные флаги CLI.
    pub access: AccessMode,
    /// Модель из конфига или `--model`; `None` — выбор самого CLI.
    pub model: Option<&'a str>,
    /// Дополнительные аргументы из конфига (доверенные, задаёт пользователь).
    pub extra_args: &'a [String],
}

/// Готовая командная строка агента.
///
/// VYNX запускает процесс напрямую с этими аргументами, без shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub args: Vec<String>,
    /// Текст для stdin; `None` — stdin закрыт (`/dev/null`, `NUL`).
    pub stdin: Option<String>,
    pub extra_env: Vec<(String, String)>,
}

/// Адаптер одного официального CLI.
///
/// Адаптер не хранит токены и не работает с API провайдера: он только знает,
/// какими флагами запустить установленный CLI и как разобрать его вывод.
pub trait AgentAdapter: Send + Sync {
    fn provider(&self) -> ProviderId;

    /// Имя команды по умолчанию, которое ищется в PATH.
    fn default_program(&self) -> &'static str;

    /// Что показать пользователю для входа через официальный CLI.
    fn login_hint(&self) -> &'static str;

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError>;

    fn output_parser(&self) -> Box<dyn OutputParser>;
}
