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

    /// Проверить, что дополнительные аргументы не переопределяют режим
    /// доступа (sandbox, approval-mode, агента и т. п.). Адаптеры вызывают
    /// это до сборки команды, чтобы `extra_args` не могли повысить доступ.
    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        let _ = extra_args;
        Ok(())
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError>;

    fn output_parser(&self) -> Box<dyn OutputParser>;
}

/// Отклонить дополнительные аргументы, которые меняют режим доступа CLI.
///
/// `long_flags` сравниваются как точное имя или `--flag=value`; `short_flags`
/// — как точное имя или любой аргумент, начинающийся с короткого флага
/// (например, `-sfoo`). Короткие флаги не должны матчить `--...`.
pub(crate) fn reject_access_flags(
    provider: ProviderId,
    extra_args: &[String],
    long_flags: &[&str],
    short_flags: &[&str],
) -> Result<(), AgentError> {
    for arg in extra_args {
        let is_long = long_flags.iter().any(|flag| {
            arg == flag
                || arg
                    .strip_prefix(flag)
                    .is_some_and(|rest| rest.starts_with('='))
        });
        let is_short = short_flags
            .iter()
            .any(|flag| arg == flag || (!arg.starts_with("--") && arg.starts_with(flag)));
        if is_long || is_short {
            return Err(AgentError::Adapter {
                provider,
                reason: format!(
                    "аргумент `{arg}` в extra_args меняет режим доступа; VYNX управляет доступом только через `--access` или поле `access` роли"
                ),
            });
        }
    }
    Ok(())
}
