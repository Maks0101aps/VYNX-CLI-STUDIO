use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Официальные CLI, которые умеет запускать VYNX.
///
/// `ProviderId` — это не модель и не аккаунт, а конкретная установленная
/// программа. Авторизация и выбор модели остаются на стороне самого CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderId {
    Codex,
    Gemini,
    Opencode,
}

impl ProviderId {
    pub const ALL: [ProviderId; 3] = [ProviderId::Codex, ProviderId::Gemini, ProviderId::Opencode];

    /// Имя команды по умолчанию и строковое представление в конфигах.
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::Codex => "codex",
            ProviderId::Gemini => "gemini",
            ProviderId::Opencode => "opencode",
        }
    }

    /// Команда, которая ищется в PATH, если в конфиге не указан `binary`.
    pub fn default_program(self) -> &'static str {
        self.as_str()
    }

    /// Название для интерфейса.
    pub fn title(self) -> &'static str {
        match self {
            ProviderId::Codex => "Codex",
            ProviderId::Gemini => "Gemini",
            ProviderId::Opencode => "OpenCode",
        }
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProviderId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "codex" => Ok(ProviderId::Codex),
            "gemini" => Ok(ProviderId::Gemini),
            "opencode" | "open-code" => Ok(ProviderId::Opencode),
            other => Err(format!(
                "неизвестный агент «{other}» (ожидается codex, gemini или opencode)"
            )),
        }
    }
}

/// Режим доступа агента к проекту.
///
/// Уровни намеренно простые и явные: чтение, изменения в рабочей копии и
/// полный доступ. Конкретные флаги для каждого CLI выбирает адаптер.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessMode {
    /// Только чтение: агент изучает проект, но не меняет файлы.
    ReadOnly,
    /// Изменения в проекте: агент может править файлы, но не получает
    /// неограниченный доступ к системе.
    WorkspaceWrite,
    /// Полный доступ: агент может выполнять команды без подтверждений.
    FullAccess,
}

impl AccessMode {
    pub const ALL: [AccessMode; 3] = [
        AccessMode::ReadOnly,
        AccessMode::WorkspaceWrite,
        AccessMode::FullAccess,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "read-only",
            AccessMode::WorkspaceWrite => "workspace-write",
            AccessMode::FullAccess => "full-access",
        }
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "только чтение",
            AccessMode::WorkspaceWrite => "изменения в проекте",
            AccessMode::FullAccess => "полный доступ",
        }
    }

    /// Короткое пояснение для пользователя перед запуском.
    pub fn description_ru(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "агент изучает проект и не должен менять файлы",
            AccessMode::WorkspaceWrite => {
                "агент может менять файлы проекта; команды вне разрешённого — по правилам CLI"
            }
            AccessMode::FullAccess => {
                "агент может менять файлы и выполнять команды без подтверждений — используйте осознанно"
            }
        }
    }
}

impl fmt::Display for AccessMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AccessMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read-only" | "readonly" | "read" => Ok(AccessMode::ReadOnly),
            "workspace-write" | "workspace" | "write" => Ok(AccessMode::WorkspaceWrite),
            "full-access" | "full" | "danger-full-access" => Ok(AccessMode::FullAccess),
            other => Err(format!(
                "неизвестный режим доступа «{other}» (ожидается read-only, workspace-write или full-access)"
            )),
        }
    }
}

/// Стратегия сведения результатов из изолированных worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    /// Автоматически вливать ветки шагов в текущую ветку проекта.
    Auto,
    /// Оставить ветки шагов для ручного слияния или cherry-pick.
    Manual,
    /// Не сводить и не сохранять изменения шагов (только отчёт и логи).
    None,
}

impl MergeStrategy {
    pub const ALL: [MergeStrategy; 3] = [
        MergeStrategy::Auto,
        MergeStrategy::Manual,
        MergeStrategy::None,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MergeStrategy::Auto => "auto",
            MergeStrategy::Manual => "manual",
            MergeStrategy::None => "none",
        }
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            MergeStrategy::Auto => "автоматически",
            MergeStrategy::Manual => "вручную (ветки сохраняются)",
            MergeStrategy::None => "не сводить",
        }
    }
}

impl fmt::Display for MergeStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MergeStrategy {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(MergeStrategy::Auto),
            "manual" => Ok(MergeStrategy::Manual),
            "none" | "off" => Ok(MergeStrategy::None),
            other => Err(format!(
                "неизвестная стратегия сведения «{other}» (ожидается auto, manual или none)"
            )),
        }
    }
}

/// Итог сведения одного шага или запуска в целом.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStatus {
    /// Ветка шага влита в проект.
    Merged,
    /// Ветка сохранена, слияние выполняет пользователь.
    Manual,
    /// Сведение не выполнялось (стратегия `none` или шаг не завершён).
    Skipped,
    /// Возник конфликт слияния; ветка сохранена, слияние отменено.
    Conflict,
    /// Не удалось выполнить слияние по технической причине.
    Failed,
}

impl MergeStatus {
    pub fn label_ru(self) -> &'static str {
        match self {
            MergeStatus::Merged => "сведено",
            MergeStatus::Manual => "вручную (ветка сохранена)",
            MergeStatus::Skipped => "не сводилось",
            MergeStatus::Conflict => "конфликт",
            MergeStatus::Failed => "ошибка сведения",
        }
    }

    /// Конфликт или ошибка сведения делают запуск неуспешным.
    pub fn is_success(self) -> bool {
        matches!(
            self,
            MergeStatus::Merged | MergeStatus::Manual | MergeStatus::Skipped
        )
    }
}

/// Тип запуска: один агент или цепочка ролей.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Single,
    Team,
}

impl RunKind {
    pub fn label_ru(self) -> &'static str {
        match self {
            RunKind::Single => "один агент",
            RunKind::Team => "команда",
        }
    }
}

/// Состояние запуска или шага.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Шаг запланирован, но ещё не начинался.
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn label_ru(self) -> &'static str {
        match self {
            RunStatus::Pending => "ожидает",
            RunStatus::Running => "выполняется",
            RunStatus::Succeeded => "успешно",
            RunStatus::Failed => "ошибка",
            RunStatus::Cancelled => "остановлен",
        }
    }

    pub fn is_success(self) -> bool {
        matches!(self, RunStatus::Succeeded)
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        )
    }
}

/// Типовая причина сбоя, распознанная по тексту ошибки.
///
/// Это только подсказка пользователю: VYNX не знает точных квот и не пытается
/// обойти лимиты провайдера.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Quota,
    Auth,
    CommandNotFound,
    Timeout,
    /// CLI завершился успешно, но его вывод не удалось разобрать как
    /// ожидаемый структурированный ответ (битый JSON, нет итогового поля).
    InvalidResponse,
    Other,
}

impl FailureKind {
    pub fn label_ru(self) -> &'static str {
        match self {
            FailureKind::Quota => "похоже на лимит или квоту провайдера",
            FailureKind::Auth => "похоже, требуется вход в аккаунт",
            FailureKind::CommandNotFound => "похоже, не найдена команда",
            FailureKind::Timeout => "похоже на таймаут",
            FailureKind::InvalidResponse => "некорректный или неполный структурированный ответ CLI",
            FailureKind::Other => "ошибка",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_id_roundtrip() {
        for provider in ProviderId::ALL {
            let json = serde_json::to_string(&provider).unwrap();
            assert_eq!(json, format!("\"{}\"", provider.as_str()));
            let parsed: ProviderId = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, provider);
            assert_eq!(provider.as_str().parse::<ProviderId>().unwrap(), provider);
        }
    }

    #[test]
    fn access_mode_roundtrip_and_aliases() {
        for mode in AccessMode::ALL {
            assert_eq!(mode.as_str().parse::<AccessMode>().unwrap(), mode);
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{}\"", mode.as_str()));
            let parsed: AccessMode = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, mode);
        }
        assert_eq!(
            "write".parse::<AccessMode>().unwrap(),
            AccessMode::WorkspaceWrite
        );
        assert_eq!(
            "full".parse::<AccessMode>().unwrap(),
            AccessMode::FullAccess
        );
        assert!("unknown".parse::<AccessMode>().is_err());
    }
}
