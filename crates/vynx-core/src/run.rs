use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{
    AccessMode, FailureKind, MergeStatus, MergeStrategy, ProviderId, RunKind, RunStatus,
};

/// Текущее время в UTC, RFC 3339 с миллисекундами.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Ссылка на проект, к которому относится запуск.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRef {
    pub name: String,
    /// Канонический абсолютный путь на момент запуска.
    pub path: String,
}

/// Использование токенов, если CLI сообщил о нём в структурированном выводе.
///
/// Все поля необязательны: VYNX показывает только то, что реально вернул CLI,
/// и не оценивает квоты и стоимость самостоятельно.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

impl Usage {
    pub fn is_empty(&self) -> bool {
        self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.total_tokens.is_none()
            && self.cached_input_tokens.is_none()
            && self.cost_usd.is_none()
    }

    pub fn into_option(self) -> Option<Usage> {
        if self.is_empty() { None } else { Some(self) }
    }

    /// Короткая строка для терминала: только известные значения.
    pub fn summary_ru(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(input) = self.input_tokens {
            parts.push(format!("вход {input}"));
        }
        if let Some(output) = self.output_tokens {
            parts.push(format!("ответ {output}"));
        }
        if let Some(total) = self.total_tokens {
            parts.push(format!("всего {total}"));
        }
        if let Some(cached) = self.cached_input_tokens {
            parts.push(format!("из кэша {cached}"));
        }
        if let Some(cost) = self.cost_usd {
            parts.push(format!("${cost:.4}"));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(", "))
        }
    }
}

/// Изменение файла в рабочей копии git.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    /// Код из `git status --porcelain` (например, `M`, `A`, `??`, `R`).
    pub status: String,
    /// Файл уже был изменён до запуска (возможно, агент менял его и дальше).
    #[serde(default)]
    pub preexisting: bool,
}

/// Результат одного шага: одного агента или одной роли команды.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepRecord {
    /// Номер шага, начиная с 1.
    pub index: usize,
    /// `task` для одиночного запуска или имя роли (`planner`, `builder`, ...).
    pub role: String,
    pub agent: ProviderId,
    pub access: AccessMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Полный текст задания, переданный агенту на этом шаге.
    #[serde(default)]
    pub prompt: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Итоговый текстовый ответ агента.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_response: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<FailureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Папка с логами шага относительно папки запуска (например, `steps/01-planner`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_dir: Option<String>,
    /// Абсолютный путь к изолированному worktree шага (если шаг выполнялся в нём).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Временная ветка worktree, созданная для шага.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// Коммит, от которого создан worktree (и база для diff/слияния).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    /// Коммит с изменениями шага в ветке worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Файлы, изменённые шагом в его worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<FileChange>>,
    /// Сохранённый diff шага (может быть обрезан по размеру).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

impl StepRecord {
    pub fn new_pending(
        index: usize,
        role: impl Into<String>,
        agent: ProviderId,
        access: AccessMode,
        model: Option<String>,
    ) -> Self {
        Self {
            index,
            role: role.into(),
            agent,
            access,
            model,
            prompt: String::new(),
            status: RunStatus::Pending,
            started_at: None,
            finished_at: None,
            duration_ms: None,
            exit_code: None,
            final_response: None,
            error: None,
            failure_kind: None,
            hint: None,
            usage: None,
            log_dir: None,
            worktree_path: None,
            worktree_branch: None,
            base_commit: None,
            commit: None,
            changes: None,
            diff: None,
        }
    }
}

/// Итог сведения одного шага из worktree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepMerge {
    pub step_index: usize,
    pub role: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub status: MergeStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Отчёт о сведении результатов worktree-запуска.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeReport {
    pub strategy: MergeStrategy,
    pub status: MergeStatus,
    pub base_commit: String,
    #[serde(default)]
    pub steps: Vec<StepMerge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Полная запись запуска. Хранится в `~/.vynx/history/<id>/run.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub kind: RunKind,
    /// Исходная задача пользователя.
    pub task: String,
    pub project: ProjectRef,
    pub status: RunStatus,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    /// Запуск выполнялся в изолированном worktree (`vynx run --isolated`).
    #[serde(default)]
    pub isolated: bool,
    /// Независимые шаги команды выполнялись параллельно в отдельных worktree.
    #[serde(default)]
    pub parallel: bool,
    /// Базовый коммит, от которого создавались worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub steps: Vec<StepRecord>,
    /// Итог по рабочей копии. `None` — не git-репозиторий или git недоступен.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<FileChange>>,
    /// Отчёт о сведении результатов worktree (только для isolated/parallel).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<MergeReport>,
    /// Ошибка запуска целиком (например, падение одного из шагов команды).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RunRecord {
    pub fn new_pending(
        id: String,
        kind: RunKind,
        task: String,
        project: ProjectRef,
        git_branch: Option<String>,
        steps: Vec<StepRecord>,
    ) -> Self {
        Self {
            id,
            kind,
            task,
            project,
            status: RunStatus::Running,
            started_at: now_rfc3339(),
            finished_at: None,
            duration_ms: None,
            git_branch,
            isolated: false,
            parallel: false,
            base_commit: None,
            steps,
            changes: None,
            merge: None,
            error: None,
        }
    }

    /// Обновить итоговые поля по времени начала и текущему моменту.
    pub fn finish(&mut self, status: RunStatus, error: Option<String>) {
        let finished = Utc::now();
        self.status = status;
        self.error = error;
        if let Ok(started) = chrono::DateTime::parse_from_rfc3339(&self.started_at) {
            let ms = (finished - started.with_timezone(&Utc)).num_milliseconds();
            if ms >= 0 {
                self.duration_ms = Some(ms as u64);
            }
        }
        self.finished_at = Some(finished.to_rfc3339_opts(SecondsFormat::Millis, true));
    }

    /// Последний непустой итоговый ответ среди шагов.
    pub fn last_final_response(&self) -> Option<&str> {
        self.steps.iter().rev().find_map(|step| {
            step.final_response
                .as_deref()
                .filter(|text| !text.trim().is_empty())
        })
    }
}

/// Человекочитаемая длительность.
pub fn format_duration(ms: u64) -> String {
    if ms < 60_000 {
        format!("{:.1} с", ms as f64 / 1000.0)
    } else {
        let total_secs = ms / 1000;
        format!("{} мин {} с", total_secs / 60, total_secs % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_summary_keeps_only_known_values() {
        let usage = Usage {
            input_tokens: Some(100),
            output_tokens: None,
            total_tokens: None,
            cached_input_tokens: Some(20),
            cost_usd: None,
        };
        assert_eq!(usage.summary_ru().unwrap(), "вход 100, из кэша 20");
        assert!(Usage::default().summary_ru().is_none());
        assert!(Usage::default().into_option().is_none());
    }

    #[test]
    fn duration_is_human_readable() {
        assert_eq!(format_duration(12_340), "12.3 с");
        assert_eq!(format_duration(125_000), "2 мин 5 с");
    }

    #[test]
    fn last_final_response_skips_empty() {
        let mut record = RunRecord::new_pending(
            "id".into(),
            RunKind::Team,
            "task".into(),
            ProjectRef {
                name: "p".into(),
                path: "/p".into(),
            },
            None,
            vec![],
        );
        let mut first =
            StepRecord::new_pending(1, "planner", ProviderId::Gemini, AccessMode::ReadOnly, None);
        first.final_response = Some("план".into());
        let mut second = StepRecord::new_pending(
            2,
            "builder",
            ProviderId::Codex,
            AccessMode::WorkspaceWrite,
            None,
        );
        second.final_response = Some("  ".into());
        record.steps = vec![first, second];
        assert_eq!(record.last_final_response(), Some("план"));
    }
}
