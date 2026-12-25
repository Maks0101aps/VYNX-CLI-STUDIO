use std::fmt;
use std::path::Path;

use thiserror::Error;
use vynx_core::{AccessMode, ProviderId};

use crate::parser::OutputParser;

/// Версия CLI в формате `major.minor.patch`, найденная в выводе `--version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CliVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl CliVersion {
    /// Найти первую версию вида `X.Y` или `X.Y.Z` в строке.
    pub fn parse(text: &str) -> Option<Self> {
        fn take_number(bytes: &[u8], index: &mut usize) -> Option<u64> {
            let start = *index;
            while *index < bytes.len() && bytes[*index].is_ascii_digit() {
                *index += 1;
            }
            if start == *index {
                return None;
            }
            std::str::from_utf8(&bytes[start..*index])
                .ok()?
                .parse()
                .ok()
        }

        let bytes = text.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if !bytes[index].is_ascii_digit() {
                index += 1;
                continue;
            }
            let mut cursor = index;
            let Some(major) = take_number(bytes, &mut cursor) else {
                index += 1;
                continue;
            };
            if bytes.get(cursor) == Some(&b'.') {
                cursor += 1;
                if let Some(minor) = take_number(bytes, &mut cursor) {
                    let mut patch = 0;
                    if bytes.get(cursor) == Some(&b'.') {
                        let mut after = cursor + 1;
                        if let Some(value) = take_number(bytes, &mut after) {
                            patch = value;
                        }
                    }
                    return Some(Self {
                        major,
                        minor,
                        patch,
                    });
                }
            }
            index = cursor.max(index + 1);
        }
        None
    }
}

impl fmt::Display for CliVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Результат проверки версии установленного CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionCompatibility {
    /// Версия распознана и не ниже минимальной поддерживаемой.
    Supported { found: CliVersion },
    /// Версия ниже минимальной: ожидаемый протокол может не поддерживаться.
    TooOld {
        found: CliVersion,
        minimum: CliVersion,
    },
    /// В выводе `--version` не нашлось версии: совместимость не подтверждена.
    Unknown { minimum: CliVersion },
}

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

    /// Минимальная версия CLI, чей протокол вывода и флаги поддерживает адаптер.
    ///
    /// Это консервативный нижний порог: более старые версии получают понятную
    /// ошибку совместимости, а расхождения формата у более новых ловит строгий
    /// парсер (`InvalidResponse`).
    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    /// Проверить совместимость версии, выведенной `--version`.
    fn check_version(&self, version_line: &str) -> VersionCompatibility {
        let Some(minimum) = CliVersion::parse(self.min_version()) else {
            return VersionCompatibility::Unknown {
                minimum: CliVersion {
                    major: 0,
                    minor: 0,
                    patch: 0,
                },
            };
        };
        match CliVersion::parse(version_line) {
            Some(found) if found < minimum => VersionCompatibility::TooOld { found, minimum },
            Some(found) => VersionCompatibility::Supported { found },
            None => VersionCompatibility::Unknown { minimum },
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::CodexAdapter;

    #[test]
    fn parses_cli_version_from_version_line() {
        assert_eq!(
            CliVersion::parse("codex-cli 0.50.0"),
            Some(CliVersion {
                major: 0,
                minor: 50,
                patch: 0
            })
        );
        assert_eq!(
            CliVersion::parse("gemini v0.74.1"),
            Some(CliVersion {
                major: 0,
                minor: 74,
                patch: 1
            })
        );
        assert_eq!(
            CliVersion::parse("fake-agent 1.0.0"),
            Some(CliVersion {
                major: 1,
                minor: 0,
                patch: 0
            })
        );
        assert_eq!(
            CliVersion::parse("opencode 1.2"),
            Some(CliVersion {
                major: 1,
                minor: 2,
                patch: 0
            })
        );
        assert_eq!(CliVersion::parse("версия неизвестна"), None);
        assert_eq!(CliVersion::parse("2026-12-25"), None);
        assert_eq!(
            CliVersion {
                major: 0,
                minor: 1,
                patch: 0
            }
            .to_string(),
            "0.1.0"
        );
    }

    #[test]
    fn check_version_reports_supported_too_old_and_unknown() {
        let adapter = CodexAdapter;
        assert_eq!(
            adapter.check_version("codex-cli 0.50.0"),
            VersionCompatibility::Supported {
                found: CliVersion {
                    major: 0,
                    minor: 50,
                    patch: 0
                }
            }
        );
        assert!(matches!(
            adapter.check_version("codex-cli 0.0.9"),
            VersionCompatibility::TooOld { .. }
        ));
        assert!(matches!(
            adapter.check_version("codex-cli (dev build)"),
            VersionCompatibility::Unknown { .. }
        ));
        assert_eq!(adapter.min_version(), "0.1.0");
    }
}
