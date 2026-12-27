use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Official CLIs that VYNX can launch.
///
/// `ProviderId` is not a model or an account, but a specific installed
/// program. Authentication and model selection remain on the CLI side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderId {
    Codex,
    /// Google Antigravity CLI (`agy`). The legacy name `gemini` is accepted
    /// when reading configs and maps to this provider.
    #[serde(alias = "gemini", alias = "agy")]
    Antigravity,
    Opencode,
    /// Anthropic Claude Code CLI (`claude`).
    #[serde(alias = "claude-code")]
    Claude,
    /// Tencent WorkBuddy / CodeBuddy Code CLI (`codebuddy`).
    #[serde(alias = "codebuddy", alias = "codebuddy-code", alias = "workbuddy-ai")]
    Workbuddy,
    /// Zhipu AI / Z.ai ZCode CLI (`zcode`, GLM models).
    #[serde(alias = "glm", alias = "z-code", alias = "zai")]
    Zcode,
    /// Moonshot AI Kimi Code CLI (`kimi`).
    #[serde(alias = "kimi-code", alias = "kimi-cli", alias = "moonshot")]
    Kimi,
    /// Alibaba Qwen Code CLI (`qwen`).
    #[serde(alias = "qwen-code", alias = "qwen-cli")]
    Qwen,
    /// GitHub Copilot CLI (`copilot`).
    #[serde(alias = "github-copilot", alias = "gh-copilot")]
    Copilot,
    /// Aider AI pair programming CLI (`aider`).
    #[serde(alias = "aider-chat")]
    Aider,
    /// Cline autonomous coding CLI (`cline`).
    #[serde(alias = "cline-cli")]
    Cline,
    /// Block Goose AI agent CLI (`goose`).
    #[serde(alias = "goose-cli", alias = "block-goose")]
    Goose,
    /// Mistral Vibe coding CLI (`vibe`).
    #[serde(alias = "mistral", alias = "mistral-vibe")]
    Vibe,
    /// Roo Code CLI (`roo`).
    #[serde(alias = "roo-code", alias = "roocode")]
    Roo,
    /// Kilo Code CLI (`kilocode`).
    #[serde(alias = "kilocode", alias = "kilo-code")]
    Kilo,
}

impl ProviderId {
    pub const ALL: [ProviderId; 15] = [
        ProviderId::Codex,
        ProviderId::Antigravity,
        ProviderId::Opencode,
        ProviderId::Claude,
        ProviderId::Workbuddy,
        ProviderId::Zcode,
        ProviderId::Kimi,
        ProviderId::Qwen,
        ProviderId::Copilot,
        ProviderId::Aider,
        ProviderId::Cline,
        ProviderId::Goose,
        ProviderId::Vibe,
        ProviderId::Roo,
        ProviderId::Kilo,
    ];

    /// Default command name and string representation in configs.
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::Codex => "codex",
            ProviderId::Antigravity => "antigravity",
            ProviderId::Opencode => "opencode",
            ProviderId::Claude => "claude",
            ProviderId::Workbuddy => "workbuddy",
            ProviderId::Zcode => "zcode",
            ProviderId::Kimi => "kimi",
            ProviderId::Qwen => "qwen",
            ProviderId::Copilot => "copilot",
            ProviderId::Aider => "aider",
            ProviderId::Cline => "cline",
            ProviderId::Goose => "goose",
            ProviderId::Vibe => "vibe",
            ProviderId::Roo => "roo",
            ProviderId::Kilo => "kilo",
        }
    }

    /// Command searched in PATH if `binary` is not specified in config.
    pub fn default_program(self) -> &'static str {
        match self {
            ProviderId::Codex => "codex",
            ProviderId::Antigravity => "agy",
            ProviderId::Opencode => "opencode",
            ProviderId::Claude => "claude",
            ProviderId::Workbuddy => "codebuddy",
            ProviderId::Zcode => "zcode",
            ProviderId::Kimi => "kimi",
            ProviderId::Qwen => "qwen",
            ProviderId::Copilot => "copilot",
            ProviderId::Aider => "aider",
            ProviderId::Cline => "cline",
            ProviderId::Goose => "goose",
            ProviderId::Vibe => "vibe",
            ProviderId::Roo => "roo",
            ProviderId::Kilo => "kilocode",
        }
    }

    /// Display name for the UI.
    pub fn title(self) -> &'static str {
        match self {
            ProviderId::Codex => "Codex",
            ProviderId::Antigravity => "Antigravity",
            ProviderId::Opencode => "OpenCode",
            ProviderId::Claude => "Claude Code",
            ProviderId::Workbuddy => "WorkBuddy",
            ProviderId::Zcode => "ZCode (GLM)",
            ProviderId::Kimi => "Kimi Code",
            ProviderId::Qwen => "Qwen Code",
            ProviderId::Copilot => "GitHub Copilot",
            ProviderId::Aider => "Aider",
            ProviderId::Cline => "Cline",
            ProviderId::Goose => "Goose",
            ProviderId::Vibe => "Mistral Vibe",
            ProviderId::Roo => "Roo Code",
            ProviderId::Kilo => "Kilo Code",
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
            "antigravity" | "agy" | "gemini" => Ok(ProviderId::Antigravity),
            "opencode" | "open-code" => Ok(ProviderId::Opencode),
            "claude" | "claude-code" => Ok(ProviderId::Claude),
            "workbuddy" | "workbuddy-ai" | "codebuddy" | "codebuddy-code" => {
                Ok(ProviderId::Workbuddy)
            }
            "zcode" | "glm" | "z-code" | "zai" => Ok(ProviderId::Zcode),
            "kimi" | "kimi-code" | "kimi-cli" | "moonshot" => Ok(ProviderId::Kimi),
            "qwen" | "qwen-code" | "qwen-cli" => Ok(ProviderId::Qwen),
            "copilot" | "github-copilot" | "gh-copilot" => Ok(ProviderId::Copilot),
            "aider" | "aider-chat" => Ok(ProviderId::Aider),
            "cline" | "cline-cli" => Ok(ProviderId::Cline),
            "goose" | "goose-cli" | "block-goose" => Ok(ProviderId::Goose),
            "vibe" | "mistral" | "mistral-vibe" => Ok(ProviderId::Vibe),
            "roo" | "roo-code" | "roocode" => Ok(ProviderId::Roo),
            "kilo" | "kilocode" | "kilo-code" => Ok(ProviderId::Kilo),
            other => Err(format!(
                "unknown agent '{other}' (expected codex, antigravity, opencode, claude, workbuddy, zcode, kimi, qwen, copilot, aider, cline, goose, vibe, roo, or kilo)"
            )),
        }
    }
}

/// Agent access mode for the project.
///
/// Levels are intentionally simple and explicit: read-only, workspace writes,
/// and full access. The adapter selects the specific flags for each CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessMode {
    /// Read-only: agent inspects the project without modifying files.
    ReadOnly,
    /// Workspace write: agent can edit project files without unrestricted
    /// system access.
    WorkspaceWrite,
    /// Full access: agent can run commands without confirmation.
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

    pub fn label(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "read-only",
            AccessMode::WorkspaceWrite => "workspace-write",
            AccessMode::FullAccess => "full-access",
        }
    }

    /// Short explanation shown to the user before a run.
    pub fn description(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "agent inspects the project and should not modify files",
            AccessMode::WorkspaceWrite => {
                "agent can modify project files; other commands follow CLI rules"
            }
            AccessMode::FullAccess => {
                "agent can modify files and run commands without confirmation — use with care"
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
                "unknown access mode '{other}' (expected read-only, workspace-write, or full-access)"
            )),
        }
    }
}

/// Strategy for merging results from isolated worktrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    /// Automatically merge step branches into the current project branch.
    Auto,
    /// Keep step branches for manual merge or cherry-pick.
    Manual,
    /// Do not merge or keep step changes (report and logs only).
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

    pub fn label(self) -> &'static str {
        match self {
            MergeStrategy::Auto => "auto",
            MergeStrategy::Manual => "manual",
            MergeStrategy::None => "none",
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
                "unknown merge strategy '{other}' (expected auto, manual, or none)"
            )),
        }
    }
}

/// Merge outcome for a single step or an entire run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStatus {
    /// Step branch was merged into the project.
    Merged,
    /// Branch was kept; the user performs the merge.
    Manual,
    /// Merge was skipped (`none` strategy or incomplete step).
    Skipped,
    /// Merge conflict occurred; branch was kept and merge was aborted.
    Conflict,
    /// Merge failed due to a technical error.
    Failed,
}

impl MergeStatus {
    pub fn label(self) -> &'static str {
        match self {
            MergeStatus::Merged => "merged",
            MergeStatus::Manual => "manual",
            MergeStatus::Skipped => "skipped",
            MergeStatus::Conflict => "conflict",
            MergeStatus::Failed => "error",
        }
    }

    /// A merge conflict or error marks the run as failed.
    pub fn is_success(self) -> bool {
        matches!(
            self,
            MergeStatus::Merged | MergeStatus::Manual | MergeStatus::Skipped
        )
    }
}

/// Run type: single agent or a chain of roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Single,
    Team,
}

impl RunKind {
    pub fn label(self) -> &'static str {
        match self {
            RunKind::Single => "single",
            RunKind::Team => "team",
        }
    }
}

/// Status of a run or step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Step is scheduled but has not started yet.
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn label(self) -> &'static str {
        match self {
            RunStatus::Pending => "pending",
            RunStatus::Running => "running",
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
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

/// Common failure category inferred from error text.
///
/// This is only a hint for the user: VYNX does not know exact quotas and does
/// not attempt to bypass provider limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Quota,
    Auth,
    CommandNotFound,
    Timeout,
    /// CLI exited successfully, but its output could not be parsed as the
    /// expected structured response (malformed JSON, missing final field).
    InvalidResponse,
    Other,
}

impl FailureKind {
    pub fn label(self) -> &'static str {
        match self {
            FailureKind::Quota => "quota",
            FailureKind::Auth => "auth",
            FailureKind::CommandNotFound => "missing CLI",
            FailureKind::Timeout => "timeout",
            FailureKind::InvalidResponse => "invalid output",
            FailureKind::Other => "error",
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
    fn provider_id_accepts_legacy_gemini_and_agy_aliases() {
        for alias in ["gemini", "agy", "antigravity", "Antigravity"] {
            assert_eq!(
                alias.parse::<ProviderId>().unwrap(),
                ProviderId::Antigravity
            );
        }
        for alias in ["\"gemini\"", "\"agy\""] {
            let parsed: ProviderId = serde_json::from_str(alias).unwrap();
            assert_eq!(parsed, ProviderId::Antigravity);
        }
        let map: std::collections::BTreeMap<ProviderId, u32> =
            serde_json::from_str(r#"{"gemini": 1}"#).unwrap();
        assert_eq!(map[&ProviderId::Antigravity], 1);
        assert_eq!(ProviderId::Antigravity.default_program(), "agy");
        assert_eq!(ProviderId::Antigravity.title(), "Antigravity");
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
