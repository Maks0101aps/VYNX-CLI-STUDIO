use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::TeamStepConfig;
use crate::model::{AccessMode, ProviderId};

/// Total character budget for responses passed to subsequent team steps.
/// Full responses are always saved in run history.
pub const CONTEXT_LIMIT_CHARS: usize = 8000;

/// Role of a team step. A role is a saved instruction for an agent,
/// not a separate model or hidden integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleKind {
    Planner,
    Builder,
    Reviewer,
    Fixer,
    Custom,
}

impl RoleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RoleKind::Planner => "planner",
            RoleKind::Builder => "builder",
            RoleKind::Reviewer => "reviewer",
            RoleKind::Fixer => "fixer",
            RoleKind::Custom => "custom",
        }
    }
}

impl fmt::Display for RoleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Default access mode for a role: planner and reviewer do not modify files;
/// builder and fixer edit the project workspace.
pub fn default_access_for_role(role: RoleKind) -> AccessMode {
    match role {
        RoleKind::Planner | RoleKind::Reviewer | RoleKind::Custom => AccessMode::ReadOnly,
        RoleKind::Builder | RoleKind::Fixer => AccessMode::WorkspaceWrite,
    }
}

/// Default team: plan → build → review.
pub fn default_team() -> Vec<TeamStepConfig> {
    vec![
        TeamStepConfig::new(
            RoleKind::Planner,
            ProviderId::Antigravity,
            AccessMode::ReadOnly,
        ),
        TeamStepConfig::new(
            RoleKind::Builder,
            ProviderId::Codex,
            AccessMode::WorkspaceWrite,
        ),
        TeamStepConfig::new(
            RoleKind::Reviewer,
            ProviderId::Opencode,
            AccessMode::ReadOnly,
        ),
    ]
}

/// Built-in reusable team pipeline preset.
#[derive(Debug, Clone, Copy)]
pub struct TeamPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub steps: fn() -> Vec<TeamStepConfig>,
}

fn fast_team() -> Vec<TeamStepConfig> {
    vec![
        TeamStepConfig::new(
            RoleKind::Builder,
            ProviderId::Claude,
            AccessMode::WorkspaceWrite,
        ),
        TeamStepConfig::new(RoleKind::Reviewer, ProviderId::Codex, AccessMode::ReadOnly),
    ]
}

fn multi_vendor_team() -> Vec<TeamStepConfig> {
    vec![
        TeamStepConfig::new(
            RoleKind::Planner,
            ProviderId::Antigravity,
            AccessMode::ReadOnly,
        ),
        TeamStepConfig::new(
            RoleKind::Builder,
            ProviderId::Codex,
            AccessMode::WorkspaceWrite,
        ),
        TeamStepConfig::new(RoleKind::Reviewer, ProviderId::Claude, AccessMode::ReadOnly),
    ]
}

fn open_source_team() -> Vec<TeamStepConfig> {
    vec![
        TeamStepConfig::new(RoleKind::Planner, ProviderId::Qwen, AccessMode::ReadOnly),
        TeamStepConfig::new(
            RoleKind::Builder,
            ProviderId::Aider,
            AccessMode::WorkspaceWrite,
        ),
        TeamStepConfig::new(RoleKind::Reviewer, ProviderId::Kilo, AccessMode::ReadOnly),
    ]
}

/// Built-in team presets shown in VYNX Studio and CLI helpers.
pub const TEAM_PRESETS: [TeamPreset; 4] = [
    TeamPreset {
        id: "default",
        label: "Default",
        description: "Antigravity → Codex → OpenCode",
        steps: default_team,
    },
    TeamPreset {
        id: "fast",
        label: "Fast",
        description: "Claude Code → Codex",
        steps: fast_team,
    },
    TeamPreset {
        id: "multi-vendor",
        label: "Multi-vendor",
        description: "Antigravity → Codex → Claude Code",
        steps: multi_vendor_team,
    },
    TeamPreset {
        id: "open-source",
        label: "Open-source",
        description: "Qwen Code → Aider → Kilo Code",
        steps: open_source_team,
    },
];

const PLANNER_INSTRUCTIONS: &str = "\
You are Planner on the VYNX team. Inspect the project and the user's task, \
and produce a concise step-by-step implementation plan: which files and modules \
to change, in what order, and how to verify the result. Do not modify files or \
run commands that make changes. Output only the plan.";

const BUILDER_INSTRUCTIONS: &str = "\
You are Builder on the VYNX team. Implement the user's task following the plan \
from previous steps. Inspect the current state of the project, make the needed \
file changes, and, when appropriate and safe, verify the result with available \
tests or builds. Work only inside the project directory. In your response, \
briefly list what was done, which files were changed, and the verification result.";

const REVIEWER_INSTRUCTIONS: &str = "\
You are Reviewer on the VYNX team. Review the changes made in previous steps: \
inspect git diff and the modified files. Do not modify files or run commands \
that make changes. Identify bugs, risks, and gaps. List findings ordered by \
severity; if everything looks good, say so.";

const FIXER_INSTRUCTIONS: &str = "\
You are Fixer on the VYNX team. Fix the confirmed findings from the review. \
Make minimal, targeted changes without redoing unrelated work. When appropriate, \
verify the fixes with available tests or builds. In your response, list what was \
fixed and the verification result.";

/// Step instructions: custom from config or built-in for the role.
pub fn instructions_for(step: &TeamStepConfig) -> String {
    if let Some(text) = step.instructions.as_deref() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    match step.role {
        RoleKind::Planner => PLANNER_INSTRUCTIONS.to_string(),
        RoleKind::Builder => BUILDER_INSTRUCTIONS.to_string(),
        RoleKind::Reviewer => REVIEWER_INSTRUCTIONS.to_string(),
        RoleKind::Fixer => FIXER_INSTRUCTIONS.to_string(),
        RoleKind::Custom => String::new(),
    }
}

/// Output of a previous step passed along the chain.
#[derive(Debug, Clone, Copy)]
pub struct PreviousOutput<'a> {
    pub index: usize,
    pub role: &'a str,
    pub agent: ProviderId,
    pub response: Option<&'a str>,
}

/// Truncate text to a character limit (not bytes) and mark the truncation.
pub fn truncate_for_context(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit - limit / 4).collect();
    let tail = &text[text
        .char_indices()
        .nth(total - limit / 4)
        .map_or(text.len(), |(i, _)| i)..];
    format!("{head}\n…[truncated: showing {limit} of {total} chars]{tail}")
}

/// A previous conversation turn passed into a follow-up prompt.
#[derive(Debug, Clone, Copy)]
pub struct ChatTurn<'a> {
    pub role: &'a str,
    pub content: &'a str,
}

/// Build a follow-up prompt that includes previous conversation turns within
/// the shared context budget. When `turns` is empty, returns `task.trim()` as-is.
pub fn build_followup_prompt(turns: &[ChatTurn<'_>], task: &str) -> String {
    let trimmed = task.trim();
    if turns.is_empty() {
        return trimmed.to_string();
    }
    let recent = &turns[turns.len().saturating_sub(12)..];
    let limit = (CONTEXT_LIMIT_CHARS / recent.len()).max(256);
    let mut prompt = String::from("## Conversation History\n");
    for turn in recent {
        let body = turn.content.trim();
        if body.is_empty() {
            continue;
        }
        prompt.push_str(&format!(
            "\n### {}\n\n{}\n",
            turn.role,
            truncate_for_context(body, limit)
        ));
    }
    prompt.push_str("\n## Current Task\n\n");
    prompt.push_str(trimmed);
    prompt
}

/// Build the prompt for a team step: role instructions, user task, and
/// previous step outputs (within the context budget).
pub fn build_step_prompt(
    step: &TeamStepConfig,
    task: &str,
    previous: &[PreviousOutput<'_>],
) -> String {
    let mut prompt = String::new();
    let instructions = instructions_for(step);
    if !instructions.is_empty() {
        prompt.push_str(&instructions);
        prompt.push_str("\n\n");
    }
    prompt.push_str("## User Task\n\n");
    prompt.push_str(task.trim());
    if !previous.is_empty() {
        prompt.push_str("\n\n## Previous Step Results\n");
        // Reserve room for recent steps. Never truncate the user's task.
        let recent = &previous[previous.len().saturating_sub(8)..];
        let limit = CONTEXT_LIMIT_CHARS / recent.len();
        for item in recent {
            prompt.push_str(&format!(
                "\n### Step {} · {} · {}\n\n",
                item.index,
                item.role,
                item.agent.title()
            ));
            match item.response.map(str::trim).filter(|text| !text.is_empty()) {
                Some(response) => {
                    prompt.push_str(&truncate_for_context(response, limit));
                }
                None => prompt.push_str("(no text response)"),
            }
            prompt.push('\n');
        }
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TeamStepConfig;

    #[test]
    fn default_team_matches_product_example() {
        let team = default_team();
        let names: Vec<String> = team.iter().map(TeamStepConfig::effective_name).collect();
        let agents: Vec<ProviderId> = team.iter().map(|step| step.agent).collect();
        let access: Vec<AccessMode> = team.iter().map(TeamStepConfig::effective_access).collect();
        assert_eq!(names, ["planner", "builder", "reviewer"]);
        assert_eq!(
            agents,
            [
                ProviderId::Antigravity,
                ProviderId::Codex,
                ProviderId::Opencode
            ]
        );
        assert_eq!(
            access,
            [
                AccessMode::ReadOnly,
                AccessMode::WorkspaceWrite,
                AccessMode::ReadOnly
            ]
        );
    }

    #[test]
    fn planner_prompt_contains_instruction_and_task_without_previous() {
        let step = default_team().remove(0);
        let prompt = build_step_prompt(&step, "  Add retries  ", &[]);
        assert!(prompt.contains("You are Planner"));
        assert!(prompt.contains("## User Task\n\nAdd retries"));
        assert!(!prompt.contains("Previous Step Results"));
    }

    #[test]
    fn builder_prompt_includes_plan_and_reviewer_gets_both() {
        let team = default_team();
        let plan = "1. Update client\n2. Add test";
        let previous = [PreviousOutput {
            index: 1,
            role: "planner",
            agent: ProviderId::Antigravity,
            response: Some(plan),
        }];
        let builder_prompt = build_step_prompt(&team[1], "Task", &previous);
        assert!(builder_prompt.contains("You are Builder"));
        assert!(builder_prompt.contains("### Step 1 · planner · Antigravity"));
        assert!(builder_prompt.contains(plan));

        let previous = [
            previous[0],
            PreviousOutput {
                index: 2,
                role: "builder",
                agent: ProviderId::Codex,
                response: None,
            },
        ];
        let reviewer_prompt = build_step_prompt(&team[2], "Task", &previous);
        assert!(reviewer_prompt.contains("You are Reviewer"));
        assert!(reviewer_prompt.contains("(no text response)"));
        assert!(reviewer_prompt.contains(plan));
    }

    #[test]
    fn previous_output_is_truncated_by_chars() {
        let long = "é".repeat(CONTEXT_LIMIT_CHARS + 50);
        let truncated = truncate_for_context(&long, CONTEXT_LIMIT_CHARS);
        assert!(truncated.contains("truncated"));
        assert_eq!(
            truncated.chars().count(),
            CONTEXT_LIMIT_CHARS + "\n…[truncated: showing 8000 of 8050 chars]".chars().count()
        );
        assert_eq!(truncate_for_context("short", 100), "short");

        let step = TeamStepConfig::new(
            RoleKind::Reviewer,
            ProviderId::Opencode,
            AccessMode::ReadOnly,
        );
        let prompt = build_step_prompt(
            &step,
            "Task",
            &[PreviousOutput {
                index: 1,
                role: "builder",
                agent: ProviderId::Codex,
                response: Some(&long),
            }],
        );
        assert!(prompt.contains("truncated: showing 8000 of 8050"));
    }

    #[test]
    fn custom_instructions_override_defaults() {
        let step = TeamStepConfig {
            role: RoleKind::Planner,
            name: None,
            agent: ProviderId::Codex,
            access: None,
            instructions: Some("Custom instruction".into()),
        };
        assert_eq!(instructions_for(&step), "Custom instruction");
        assert!(
            build_step_prompt(&step, "Task", &[]).starts_with("Custom instruction\n\n## User Task")
        );
    }

    #[test]
    fn followup_prompt_includes_prior_turns_and_truncates() {
        assert_eq!(build_followup_prompt(&[], "  hello  "), "hello");

        let long_reply = "x".repeat(12_000);
        let turns = [
            ChatTurn {
                role: "User",
                content: "First question",
            },
            ChatTurn {
                role: "Assistant",
                content: &long_reply,
            },
        ];
        let prompt = build_followup_prompt(&turns, "Follow-up question");
        assert!(prompt.contains("## Conversation History"), "{prompt}");
        assert!(prompt.contains("### User\n\nFirst question"), "{prompt}");
        assert!(prompt.contains("truncated:"), "{prompt}");
        assert!(prompt.ends_with("## Current Task\n\nFollow-up question"));
    }
}
