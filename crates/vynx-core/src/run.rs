use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{
    AccessMode, FailureKind, MergeStatus, MergeStrategy, ProviderId, RunKind, RunStatus,
};

/// Current UTC time in RFC 3339 format with milliseconds.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Reference to the project a run belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRef {
    pub name: String,
    /// Canonical absolute path at the time of the run.
    pub path: String,
}

/// Token usage reported by the CLI in structured output.
///
/// All fields are optional: VYNX only displays what the CLI actually returned
/// and never estimates quotas or costs on its own.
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

    /// Short terminal summary containing only known values.
    pub fn summary_ru(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(input) = self.input_tokens {
            parts.push(format!("in {input}"));
        }
        if let Some(output) = self.output_tokens {
            parts.push(format!("out {output}"));
        }
        if let Some(total) = self.total_tokens {
            parts.push(format!("total {total}"));
        }
        if let Some(cached) = self.cached_input_tokens {
            parts.push(format!("cached {cached}"));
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

/// File change in a git working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    /// Status code from `git status --porcelain` (e.g., `M`, `A`, `??`, `R`).
    pub status: String,
    /// File was already modified before the run (the agent may have edited it further).
    #[serde(default)]
    pub preexisting: bool,
}

/// Result of a single step: one agent or one team role.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepRecord {
    /// 1-based step index.
    pub index: usize,
    /// `task` for a single run, or role name (`planner`, `builder`, ...).
    pub role: String,
    pub agent: ProviderId,
    pub access: AccessMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Full prompt text sent to the agent for this step.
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
    /// Final text response from the agent.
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
    /// Step log directory relative to the run directory (e.g., `steps/01-planner`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_dir: Option<String>,
    /// Absolute path to the step's isolated worktree (if executed in one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Temporary worktree branch created for the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// Commit the worktree was created from (also the base for diff/merge).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    /// Commit with the step's changes on the worktree branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Files modified by the step in its worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<FileChange>>,
    /// Saved step diff (may be truncated by size).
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

/// Merge result for a single step from a worktree.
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

/// Merge report for a worktree run.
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

/// Full run record stored in `~/.vynx/history/<id>/run.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub kind: RunKind,
    /// Original user task.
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
    /// Run executed in an isolated worktree (`vynx run --isolated`).
    #[serde(default)]
    pub isolated: bool,
    /// Independent team steps executed in parallel in separate worktrees.
    #[serde(default)]
    pub parallel: bool,
    /// Base commit from which worktrees were created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub steps: Vec<StepRecord>,
    /// Working tree changes summary. `None` if not a git repo or git unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<FileChange>>,
    /// Worktree merge report (only for isolated/parallel runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<MergeReport>,
    /// Overall run error (e.g., failure of one of the team steps).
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

    /// Update final fields from the start time and current timestamp.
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

    /// Last non-empty final response across steps.
    pub fn last_final_response(&self) -> Option<&str> {
        self.steps.iter().rev().find_map(|step| {
            step.final_response
                .as_deref()
                .filter(|text| !text.trim().is_empty())
        })
    }
}

/// Human-readable duration.
pub fn format_duration(ms: u64) -> String {
    if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let total_secs = ms / 1000;
        format!("{}m {}s", total_secs / 60, total_secs % 60)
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
        assert_eq!(usage.summary_ru().unwrap(), "in 100, cached 20");
        assert!(Usage::default().summary_ru().is_none());
        assert!(Usage::default().into_option().is_none());
    }

    #[test]
    fn duration_is_human_readable() {
        assert_eq!(format_duration(12_340), "12.3s");
        assert_eq!(format_duration(125_000), "2m 5s");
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
        let mut first = StepRecord::new_pending(
            1,
            "planner",
            ProviderId::Antigravity,
            AccessMode::ReadOnly,
            None,
        );
        first.final_response = Some("plan".into());
        let mut second = StepRecord::new_pending(
            2,
            "builder",
            ProviderId::Codex,
            AccessMode::WorkspaceWrite,
            None,
        );
        second.final_response = Some("  ".into());
        record.steps = vec![first, second];
        assert_eq!(record.last_final_response(), Some("plan"));
    }
}
