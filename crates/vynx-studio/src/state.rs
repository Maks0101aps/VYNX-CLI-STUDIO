//! UI-independent state for all VYNX Studio views (9 sections, matching the TUI).
//!
//! The model knows nothing about Slint or the tokio runtime: methods return
//! [`vynx_app::Command`] values, and [`AppEvent`] updates fields. This lets view
//! logic be tested without opening a window or spawning background threads.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use vynx_agents::{AgentEvent, RunEvent, UpdateInfo};
use vynx_app::ops::{self, ProjectBundle};
use vynx_app::{AppEvent, Command, RunPurpose, RunSpec};
use vynx_core::config::{ProjectConfig, ProviderConfig};
use vynx_core::trust::TrustState;
use vynx_core::{
    AccessMode, MergeStrategy, ProviderId, RunRecord, RunStatus, format_duration, new_run_id,
};

pub const MENU_LABELS: [&str; 11] = [
    "Chat",
    "Agent Team",
    "Diagnostics",
    "Models & Roles",
    "Task History",
    "Project Trust",
    "Token Usage",
    "Access Check",
    "Switch Project",
    "Code Editor",
    "Studio Constructor",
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
pub const TAB_EDITOR: usize = 9;
pub const TAB_CONSTRUCTOR: usize = 10;

/// Presentation parameters for a single agent card.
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

/// Visual representation of the trust badge: label, RGB color, and button availability.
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
pub struct QuotaRow {
    pub provider: ProviderId,
    pub title: String,
    pub state_label: String,
    pub state_rgb: (u8, u8, u8),
    pub summary: String,
    pub detail: String,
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
const CHECKING_AGENTS: &str = "Checking installed agent CLIs…";
const LOADING_HISTORY: &str = "Loading run history…";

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
    pub show_only_installed: bool,
    pub chat_model_override: String,
    pub prompt_text: String,
    pub chat_lines: Vec<ChatLine>,
    pub activity: Vec<String>,
    pub answer_text: String,
    pub status_text: String,
    pub busy: bool,
    pub active_run_id: Option<String>,
    pub active_purpose: Option<RunPurpose>,
    pub active_run_label: String,

    // Agent team
    pub team_task: String,
    pub parallel: bool,
    pub jobs: usize,
    pub merge: MergeStrategy,
    pub isolated: bool,
    pub team_lines: Vec<ChatLine>,
    pub team_steps: Vec<StepRow>,
    pub selected_step: usize,

    // History and usage
    pub history: Vec<RunRecord>,
    pub history_all_projects: bool,
    pub history_selected: usize,
    pub history_show_diff: bool,
    pub history_status_filter: Option<RunStatus>,
    pub history_query: String,
    pub usage_rows: Vec<UsageRow>,
    pub quota_rows: Vec<QuotaRow>,
    pub quotas_requested: bool,

    // Access check
    pub access_provider: usize,
    pub access_result: String,

    // Switch project
    pub project_input: String,

    // Auto-update
    pub available_update: Option<UpdateInfo>,
    pub update_downloading: bool,
    pub update_banner: String,

    // Built-in Code Editor (0.5.4)
    pub editor_files: Vec<vynx_core::editor::ProjectFile>,
    pub editor_file_filter: String,
    pub editor_active_file: Option<String>,
    pub editor_content: String,
    pub editor_saved_content: String,
    pub editor_language: vynx_core::editor::LanguageId,
    pub editor_lsp_badge: String,
    pub editor_completions: Vec<vynx_core::editor::CompletionItem>,

    // Studio Constructor & Theme (0.5.4.1)
    pub studio_profile_path: PathBuf,
    pub studio_profile: vynx_core::studio_config::StudioProfile,
}

impl StudioViewState {
    /// Load a project; on error the window still opens with the default config.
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
                state.status_text = format!("Failed to read project config: {err}");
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
                state_label: "checking…".to_string(),
                state_rgb: CYAN,
                detail: "Waiting for CLI version check".to_string(),
                login_hint: String::new(),
                available: false,
                checking: true,
                installing: false,
                install_error: String::new(),
            })
            .collect();
        let team_steps = team_rows(&project_config);
        let studio_profile_path = vynx_core::studio_config::studio_profile_path();
        let studio_profile = vynx_core::studio_config::load_studio_profile(&studio_profile_path);
        let editor_files = if studio_profile.modules.code_editor {
            vynx_core::editor::list_project_files(&project, 400)
        } else {
            Vec::new()
        };
        Self {
            project_input: project.display().to_string(),
            available_update: None,
            update_downloading: false,
            update_banner: String::new(),
            editor_files,
            editor_file_filter: String::new(),
            editor_active_file: None,
            editor_content: String::new(),
            editor_saved_content: String::new(),
            editor_language: vynx_core::editor::LanguageId::PlainText,
            editor_lsp_badge: "Local engine".to_string(),
            editor_completions: Vec::new(),
            studio_profile_path,
            studio_profile,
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
            show_only_installed: false,
            chat_model_override: String::new(),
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
            history_show_diff: false,
            history_status_filter: None,
            history_query: String::new(),
            usage_rows: Vec::new(),
            quota_rows: default_quota_rows(),
            quotas_requested: false,
            access_provider: 0,
            access_result: String::new(),
        }
    }

    /// Reload state for another project directory (while idle).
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
                "Trust not required (safe permissions)",
                GREEN,
                false,
                false,
                "Current project permissions do not require approval. You can run agents right away."
                    .to_string(),
            ),
            TrustState::Trusted { record } => (
                "Project trust approved",
                GREEN,
                false,
                true,
                format!(
                    "Approved permissions: {}.\nChanging settings requires re-approving trust.",
                    record.permissions.join(", ")
                ),
            ),
            TrustState::Untrusted => (
                "Project not trusted — approve access before writing",
                AMBER,
                true,
                false,
                "Project config includes write permissions. Trust is granted before running and stored locally in $VYNX_HOME/trusted_projects.json.".to_string(),
            ),
            TrustState::Changed { added, removed, .. } => (
                "Permissions changed — re-approval required",
                RED,
                true,
                true,
                format!(
                    "Added: {}\nRemoved: {}\nReview the new permissions and approve access.",
                    if added.is_empty() {
                        "none".to_string()
                    } else {
                        added.join(", ")
                    },
                    if removed.is_empty() {
                        "none".to_string()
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
            if agent.checking
                || !agent.provider.meta().install_kind.auto_installable()
                || !(index == i as i32 || (index == -1 && !agent.available))
            {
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
                Ok(version) => format!("{} CLI installed · {version}", agent.title),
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
            agent.state_label = "checking…".to_string();
            agent.state_rgb = CYAN;
        }
        self.status_text = CHECKING_AGENTS.to_string();
        Command::RefreshProbes {
            configs: self.configs.clone(),
        }
    }

    pub fn mark_quotas_checking(&mut self) -> Command {
        self.quotas_requested = true;
        for row in &mut self.quota_rows {
            row.state_label = "checking…".to_string();
            row.state_rgb = CYAN;
            row.summary.clear();
            row.detail = "Querying remaining quota via official CLI…".to_string();
        }
        self.status_text = "Checking account quotas…".to_string();
        Command::RefreshQuotas {
            configs: self.configs.clone(),
        }
    }

    /// Whether a given Studio tab is enabled in the user's modular profile.
    pub fn is_tab_enabled(&self, index: usize) -> bool {
        match index {
            TAB_TEAM => self.studio_profile.modules.agent_team,
            TAB_HISTORY => self.studio_profile.modules.task_history,
            TAB_USAGE => self.studio_profile.modules.token_usage,
            TAB_ACCESS => self.studio_profile.modules.access_check,
            TAB_EDITOR => self.studio_profile.modules.code_editor,
            _ => true,
        }
    }

    /// Switch active tab; automatically requests quotas on first visit to Token Stats.
    pub fn on_tab_selected(&mut self, index: usize) -> Option<Command> {
        let clamped = index.min(MENU_LABELS.len() - 1);
        self.tab = if self.is_tab_enabled(clamped) {
            clamped
        } else {
            TAB_CHAT
        };
        if self.tab == TAB_EDITOR && self.editor_files.is_empty() {
            self.refresh_editor_files();
        }
        if self.tab == TAB_USAGE && !self.quotas_requested {
            return Some(self.mark_quotas_checking());
        }
        None
    }

    pub fn toggle_theme(&mut self) {
        self.studio_profile.theme = self.studio_profile.theme.toggled();
        self.status_text = format!("Theme switched to {}", self.studio_profile.theme.label());
        self.persist_studio_profile();
    }

    pub fn set_light_theme(&mut self, light: bool) {
        self.studio_profile.theme = if light {
            vynx_core::studio_config::StudioTheme::Light
        } else {
            vynx_core::studio_config::StudioTheme::Dark
        };
        self.status_text = format!("Theme switched to {}", self.studio_profile.theme.label());
        self.persist_studio_profile();
    }

    pub fn toggle_module(&mut self, key: &str) {
        let m = &mut self.studio_profile.modules;
        let (label, enabled) = match key {
            "code-editor" => {
                m.code_editor = !m.code_editor;
                ("Built-in Code Editor", m.code_editor)
            }
            "agent-team" => {
                m.agent_team = !m.agent_team;
                ("Agent Team", m.agent_team)
            }
            "task-history" => {
                m.task_history = !m.task_history;
                ("Task History", m.task_history)
            }
            "token-usage" => {
                m.token_usage = !m.token_usage;
                ("Token Usage", m.token_usage)
            }
            "access-check" => {
                m.access_check = !m.access_check;
                ("Access Check", m.access_check)
            }
            "details-pane" => {
                m.details_pane = !m.details_pane;
                ("Live Details Pane", m.details_pane)
            }
            _ => return,
        };
        if key == "code-editor" && enabled && self.editor_files.is_empty() {
            self.refresh_editor_files();
        }
        if !self.is_tab_enabled(self.tab) {
            self.tab = TAB_CHAT;
        }
        self.status_text = format!(
            "{label} {} · saved to studio.json",
            if enabled { "enabled" } else { "disabled" }
        );
        self.persist_studio_profile();
    }

    pub fn apply_studio_preset(&mut self, preset_index: usize) {
        let Some(&preset) = vynx_core::studio_config::StudioPreset::ALL.get(preset_index) else {
            return;
        };
        self.studio_profile.apply_preset(preset);
        if self.studio_profile.modules.code_editor && self.editor_files.is_empty() {
            self.refresh_editor_files();
        }
        if !self.is_tab_enabled(self.tab) {
            self.tab = TAB_CHAT;
        }
        self.status_text = format!("Studio preset applied: {}", preset.label());
        self.persist_studio_profile();
    }

    fn persist_studio_profile(&mut self) {
        if let Err(err) = vynx_core::studio_config::save_studio_profile(
            &self.studio_profile_path,
            &self.studio_profile,
        ) {
            self.status_text = format!("Failed to save Studio profile: {err}");
        }
    }

    pub fn selected_default_access(&self) -> AccessMode {
        self.project_config
            .default_access
            .unwrap_or(AccessMode::ReadOnly)
    }

    pub fn set_provider_model(&mut self, index: usize, model: String) {
        if let Some(&provider) = ProviderId::ALL.get(index) {
            let trimmed = model.trim().to_string();
            let target = self.project_config.providers.entry(provider).or_default();
            target.model = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
            self.dirty_config = true;
            self.status_text = format!(
                "{} model set to {}",
                provider.title(),
                target.model.as_deref().unwrap_or("default (auto)")
            );
        }
    }

    pub fn toggle_show_only_installed(&mut self) {
        self.show_only_installed = !self.show_only_installed;
        self.status_text = if self.show_only_installed {
            "Showing installed CLIs only in sidebar".to_string()
        } else {
            format!("Showing all {} CLIs in sidebar", self.agents.len())
        };
    }

    pub fn cycle_provider_model_preset(&mut self, index: usize) {
        let Some(&provider) = ProviderId::ALL.get(index) else {
            return;
        };
        let presets = provider.meta().presets;
        if presets.is_empty() {
            return;
        }
        let current = self
            .project_config
            .providers
            .get(&provider)
            .and_then(|c| c.model.as_deref())
            .or_else(|| self.configs.get(&provider).and_then(|c| c.model.as_deref()))
            .unwrap_or("");
        let next = match presets.iter().position(|p| p.id == current) {
            None => presets[0].id.to_string(),
            Some(pos) if pos + 1 < presets.len() => presets[pos + 1].id.to_string(),
            Some(_) => String::new(),
        };
        self.set_provider_model(index, next);
    }

    pub fn apply_team_preset(&mut self, index: usize) {
        let Some(preset) = vynx_core::TEAM_PRESETS.get(index) else {
            return;
        };
        self.project_config.team = Some((preset.steps)());
        self.dirty_config = true;
        self.team_steps = team_rows(&self.project_config);
        self.selected_step = 0;
        self.status_text = format!(
            "Applied team preset: {} ({})",
            preset.label, preset.description
        );
    }

    pub fn save_current_settings(&mut self) -> Command {
        let default_access = self.selected_default_access();
        self.project_config.default_access = Some(default_access);
        self.dirty_config = true;
        self.status_text = "Saving settings and checking trust…".to_string();
        Command::SaveConfig {
            project: self.project.clone(),
            config: self.project_config.clone(),
            expected_original: self.config_original.clone(),
        }
    }

    pub fn model_rows(&self) -> Vec<ModelRow> {
        ProviderId::ALL
            .iter()
            .map(|provider| ModelRow {
                provider: provider.as_str().to_string(),
                title: provider.title().to_string(),
                model: self
                    .project_config
                    .providers
                    .get(provider)
                    .and_then(|c| c.model.clone())
                    .or_else(|| self.configs.get(provider).and_then(|c| c.model.clone()))
                    .unwrap_or_default(),
            })
            .collect()
    }

    pub fn filtered_history(&self) -> Vec<&RunRecord> {
        let needle = self.history_query.trim().to_ascii_lowercase();
        self.history
            .iter()
            .filter(|record| {
                self.history_status_filter
                    .is_none_or(|status| record.status == status)
            })
            .filter(|record| {
                needle.is_empty()
                    || record.task.to_ascii_lowercase().contains(&needle)
                    || record.id.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    pub fn history_status_label(&self) -> &'static str {
        match self.history_status_filter {
            None => "All statuses",
            Some(RunStatus::Succeeded) => "Succeeded",
            Some(RunStatus::Failed) => "Failed",
            Some(RunStatus::Cancelled) => "Cancelled",
            Some(RunStatus::Running) => "Running",
            Some(RunStatus::Pending) => "Pending",
        }
    }

    pub fn cycle_history_status(&mut self) {
        self.history_status_filter = match self.history_status_filter {
            None => Some(RunStatus::Succeeded),
            Some(RunStatus::Succeeded) => Some(RunStatus::Failed),
            Some(RunStatus::Failed) => Some(RunStatus::Cancelled),
            _ => None,
        };
        let len = self.filtered_history().len();
        if self.history_selected >= len {
            self.history_selected = len.saturating_sub(1);
        }
    }

    pub fn set_history_query(&mut self, query: String) {
        self.history_query = query;
        let len = self.filtered_history().len();
        if self.history_selected >= len {
            self.history_selected = len.saturating_sub(1);
        }
    }

    pub fn run_rows(&self) -> Vec<RunRow> {
        self.filtered_history()
            .into_iter()
            .map(|record| {
                let mode = if record.parallel {
                    "parallel · worktree".to_string()
                } else if record.isolated {
                    "isolated worktree".to_string()
                } else {
                    record.kind.label().to_string()
                };
                RunRow {
                    id: short_id(&record.id),
                    task: record.task.clone(),
                    status: record.status.label().to_string(),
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

    /// Token usage summary from loaded history (real CLI data only).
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

    /// Prepare a single chat run and return the controller command.
    pub fn begin_prompt(&mut self, prompt: &str) -> Result<Command, String> {
        if self.installing() {
            return Err("Wait for CLI installation to finish".into());
        }
        let task = prompt.trim();
        if task.is_empty() {
            return Err("Enter a task before sending".to_string());
        }
        if self.busy {
            return Err(
                "A run is already active — wait for it to finish or click Stop".to_string(),
            );
        }
        let provider = self.selected_provider();
        let access = self.selected_default_access();
        let prior_turns: Vec<vynx_core::roles::ChatTurn<'_>> = self
            .chat_lines
            .iter()
            .map(|line| vynx_core::roles::ChatTurn {
                role: if line.from_user { "User" } else { "Assistant" },
                content: &line.body,
            })
            .collect();
        let prompt_with_context = vynx_core::roles::build_followup_prompt(&prior_turns, task);
        let mut spec = RunSpec::single(
            self.project.clone(),
            self.configs.clone(),
            provider,
            prompt_with_context,
            access,
        );
        spec.purpose = RunPurpose::Chat;
        spec.isolated = self.isolated;
        spec.model = Some(self.chat_model_override.trim())
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.configs
                    .get(&provider)
                    .and_then(|c| c.model.clone())
                    .filter(|m| !m.trim().is_empty())
            });
        self.busy = true;
        self.prompt_text.clear();
        self.answer_text.clear();
        self.active_purpose = Some(RunPurpose::Chat);
        self.active_run_id = Some(spec.id.clone());
        self.active_run_label = format!("{} · {}", provider.title(), short_id(&spec.id));
        self.chat_lines.push(ChatLine {
            from_user: true,
            title: format!("You → {}", provider.title()),
            body: task.to_string(),
            meta: format!(
                "{} · {} · {}",
                access.label(),
                if self.isolated {
                    "worktree"
                } else {
                    "working tree"
                },
                spec.model.as_deref().unwrap_or("default model")
            ),
        });
        self.status_text =
            "Preflight check: trust, CLI availability, and working tree…".to_string();
        Ok(Command::StartRun(spec))
    }

    /// Prepare a role-chain run (sequential or parallel in worktrees).
    pub fn begin_team(&mut self, task: &str) -> Result<Command, String> {
        if self.installing() {
            return Err("Wait for CLI installation to finish".into());
        }
        let task = task.trim();
        if task.is_empty() {
            return Err("Enter a task for the team".to_string());
        }
        if self.busy {
            return Err("Wait for the current run to finish or stop it".to_string());
        }
        let team = self.project_config.effective_team();
        let Some(first) = team.first() else {
            return Err("Team is empty — check role settings".to_string());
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
            "Team · {} · {}",
            short_id(&spec.id),
            if parallel { "parallel" } else { "chain" }
        );
        self.team_steps = team_rows(&self.project_config);
        self.selected_step = 0;
        self.team_lines.clear();
        self.team_lines.push(ChatLine {
            from_user: true,
            title: "You · team task".to_string(),
            body: task.to_string(),
            meta: format!(
                "{} steps{}",
                spec.team.len(),
                if parallel {
                    format!(" · parallel · merge {}", self.merge.as_str())
                } else {
                    String::new()
                }
            ),
        });
        self.status_text = "Preflight check: team and working tree…".to_string();
        Ok(Command::StartRun(spec))
    }

    /// Live access check for an agent (read-only, one short request).
    pub fn begin_access_check(&mut self, provider: ProviderId) -> Result<Command, String> {
        if self.installing() {
            return Err("Wait for CLI installation to finish".into());
        }
        if self.busy {
            return Err("A run is already in progress — please wait".to_string());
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
            "Access check · {} · {}",
            provider.title(),
            short_id(&spec.id)
        );
        self.access_result = format!("Sending request to {} (uses quota)…", provider.title());
        self.status_text = "Running access check…".to_string();
        Ok(Command::StartRun(spec))
    }

    pub fn cancel_run(&mut self) -> Option<Command> {
        let run_id = self.active_run_id.clone()?;
        self.status_text = format!("Stopping run {} and its process tree…", short_id(&run_id));
        Some(Command::CancelRun { run_id })
    }

    /// Cancel a single step (`step` is 1-based).
    pub fn cancel_step(&mut self, step: usize) -> Option<Command> {
        let run_id = self.active_run_id.clone()?;
        self.status_text = format!("Stopping step {} of run {}…", step, short_id(&run_id));
        Some(Command::CancelStep { run_id, step })
    }

    pub fn toggle_parallel(&mut self) {
        self.parallel = !self.parallel;
        self.status_text = if self.parallel {
            "Parallel mode: independent steps in separate worktrees".to_string()
        } else {
            "Sequential role chain passing context forward".to_string()
        };
    }

    pub fn cycle_merge(&mut self) {
        let all = MergeStrategy::ALL;
        let idx = all.iter().position(|m| *m == self.merge).unwrap_or(0);
        self.merge = all[(idx + 1) % all.len()];
        self.status_text = format!("Worktree merge: {}", self.merge.label());
    }

    pub fn toggle_isolated(&mut self) {
        self.isolated = !self.isolated;
        self.status_text = if self.isolated {
            "Single run in an isolated worktree".to_string()
        } else {
            "Single run in the project working tree".to_string()
        };
    }

    /// Build a save-settings command from current editor fields.
    pub fn save_settings(
        &mut self,
        models: impl IntoIterator<Item = String>,
        default_access: AccessMode,
    ) -> Command {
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
        self.status_text = "Saving settings and checking trust…".to_string();
        Command::SaveConfig {
            project: self.project.clone(),
            config: self.project_config.clone(),
            expected_original: self.config_original.clone(),
        }
    }

    pub fn grant_trust(&mut self) -> Command {
        self.status_text = "Saving trust approval…".to_string();
        Command::GrantTrust {
            project: self.project.clone(),
            config: self.project_config.clone(),
        }
    }

    pub fn revoke_trust(&mut self) -> Command {
        self.status_text = "Revoking project trust…".to_string();
        Command::RevokeTrust {
            project: self.project.clone(),
        }
    }

    /// Toggle history scope (current project ↔ all projects) and reload.
    pub fn toggle_history_scope(&mut self) -> Command {
        self.history_all_projects = !self.history_all_projects;
        self.load_history()
    }

    /// Cycle default access mode in the settings editor (without writing to disk).
    pub fn cycle_default_access(&mut self) -> AccessMode {
        let all = AccessMode::ALL;
        let current = self.selected_default_access();
        let idx = all.iter().position(|m| *m == current).unwrap_or(0);
        let next = all[(idx + 1) % all.len()];
        self.project_config.default_access = Some(next);
        self.dirty_config = true;
        self.status_text = format!("Default access: {}", next.label());
        next
    }

    fn ensure_mutable_team(&mut self) -> &mut Vec<vynx_core::config::TeamStepConfig> {
        if self.project_config.team.is_none() {
            self.project_config.team = Some(self.project_config.effective_team());
        }
        self.project_config.team.as_mut().unwrap()
    }

    pub fn cycle_team_step_agent(&mut self, index: usize) {
        let team = self.ensure_mutable_team();
        if let Some(step) = team.get_mut(index) {
            let pos = ProviderId::ALL
                .iter()
                .position(|p| *p == step.agent)
                .unwrap_or(0);
            step.agent = ProviderId::ALL[(pos + 1) % ProviderId::ALL.len()];
            self.dirty_config = true;
            self.team_steps = team_rows(&self.project_config);
        }
    }

    pub fn cycle_team_step_access(&mut self, index: usize) {
        let team = self.ensure_mutable_team();
        if let Some(step) = team.get_mut(index) {
            let next = match step.effective_access() {
                AccessMode::ReadOnly => AccessMode::WorkspaceWrite,
                AccessMode::WorkspaceWrite => AccessMode::FullAccess,
                AccessMode::FullAccess => AccessMode::ReadOnly,
            };
            step.access = Some(next);
            self.dirty_config = true;
            self.team_steps = team_rows(&self.project_config);
        }
    }

    pub fn add_team_step(&mut self) {
        let team = self.ensure_mutable_team();
        team.push(vynx_core::config::TeamStepConfig::new(
            vynx_core::roles::RoleKind::Reviewer,
            ProviderId::Codex,
            AccessMode::ReadOnly,
        ));
        self.dirty_config = true;
        self.team_steps = team_rows(&self.project_config);
    }

    pub fn remove_team_step(&mut self, index: usize) {
        let team = self.ensure_mutable_team();
        if team.len() > 1 && index < team.len() {
            team.remove(index);
            self.dirty_config = true;
            self.team_steps = team_rows(&self.project_config);
            if self.selected_step >= self.team_steps.len() {
                self.selected_step = self.team_steps.len().saturating_sub(1);
            }
        }
    }

    pub fn load_history(&mut self) -> Command {
        self.status_text = LOADING_HISTORY.to_string();
        self.history_request()
    }

    /// Background reload should not overwrite an active run status or project error.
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

    pub fn editor_dirty(&self) -> bool {
        self.editor_active_file.is_some() && self.editor_content != self.editor_saved_content
    }

    pub fn refresh_editor_files(&mut self) {
        self.editor_files = vynx_core::editor::list_project_files(&self.project, 400);
        self.status_text = format!("Indexed {} project files", self.editor_files.len());
    }

    pub fn filtered_editor_files(&self) -> Vec<&vynx_core::editor::ProjectFile> {
        let needle = self.editor_file_filter.trim().to_ascii_lowercase();
        self.editor_files
            .iter()
            .filter(|f| needle.is_empty() || f.relative_path.to_ascii_lowercase().contains(&needle))
            .collect()
    }

    pub fn open_editor_file(&mut self, relative: &str) {
        match vynx_core::editor::read_editor_file(&self.project, relative) {
            Ok(content) => {
                let lang = vynx_core::editor::LanguageId::from_path(Path::new(relative));
                self.editor_language = lang;
                self.editor_lsp_badge = vynx_agents::detect_lsp(lang).badge();
                self.editor_completions = vynx_core::editor::suggest_completions(lang, &content, 8);
                self.editor_saved_content.clone_from(&content);
                self.editor_content = content;
                self.editor_active_file = Some(relative.to_string());
                self.status_text = format!("Opened {relative} ({})", lang.label());
            }
            Err(err) => {
                self.status_text = err.to_string();
            }
        }
    }

    pub fn update_editor_content(&mut self, content: String) {
        self.editor_completions =
            vynx_core::editor::suggest_completions(self.editor_language, &content, 8);
        self.editor_content = content;
    }

    pub fn apply_editor_completion(&mut self, index: usize) -> Option<String> {
        let item = self.editor_completions.get(index)?.clone();
        let next = vynx_core::editor::apply_completion(&self.editor_content, &item.insert_text);
        self.update_editor_content(next.clone());
        Some(next)
    }

    pub fn save_editor_file(&mut self) {
        let Some(relative) = self.editor_active_file.clone() else {
            self.status_text = "No file open to save".to_string();
            return;
        };
        match vynx_core::editor::write_editor_file(&self.project, &relative, &self.editor_content) {
            Ok(()) => {
                self.editor_saved_content.clone_from(&self.editor_content);
                self.status_text = format!("Saved {relative}");
            }
            Err(err) => {
                self.status_text = format!("Save failed: {err}");
            }
        }
    }

    pub fn create_editor_file(&mut self, relative: &str) {
        let trimmed = relative.trim();
        if trimmed.is_empty() {
            return;
        }
        match vynx_core::editor::write_editor_file(&self.project, trimmed, "") {
            Ok(()) => {
                self.refresh_editor_files();
                self.open_editor_file(trimmed);
            }
            Err(err) => {
                self.status_text = format!("Create failed: {err}");
            }
        }
    }

    pub fn ask_agent_about_active_file(&mut self) -> Option<String> {
        let rel = self.editor_active_file.clone()?;
        let prompt = format!("Inspect `{rel}` and explain or improve it: ");
        self.prompt_text.clone_from(&prompt);
        self.tab = TAB_CHAT;
        self.status_text = format!("Prepared agent prompt for {rel}");
        Some(prompt)
    }

    pub fn begin_download_update(&mut self) -> Option<Command> {
        if self.update_downloading {
            return None;
        }
        let info = self.available_update.clone()?;
        self.update_downloading = true;
        self.status_text = format!("Downloading VYNX {}…", info.latest_version);
        self.update_banner = format!("Downloading VYNX {}…", info.latest_version);
        Some(Command::DownloadUpdate(info))
    }

    pub fn prune_worktrees(&self) -> Command {
        Command::PruneWorktrees
    }

    pub fn toggle_history_diff(&mut self) {
        self.history_show_diff = !self.history_show_diff;
    }

    pub fn delete_selected_run(&self) -> Option<Command> {
        let record = *self.filtered_history().get(self.history_selected)?;
        Some(Command::DeleteRun {
            id: record.id.clone(),
        })
    }

    /// Export the currently selected run to `<project>/.vynx/exports/<run-id>.md`.
    pub fn export_selected_run_markdown(&mut self) -> Result<PathBuf, String> {
        let Some(record) = self.filtered_history().get(self.history_selected).copied() else {
            return Err("No run selected to export".to_string());
        };
        let id = record.id.clone();
        let detail = self.history_detail_text();
        let dir = self.project.join(".vynx").join("exports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create export dir: {e}"))?;
        let path = dir.join(format!("{id}.md"));
        let content = format!("# VYNX Run `{id}`\n\n{detail}\n");
        std::fs::write(&path, content).map_err(|e| format!("Failed to write export: {e}"))?;
        self.status_text = format!("Exported run {} to {}", short_id(&id), path.display());
        self.record_activity(self.status_text.clone());
        Ok(path)
    }

    pub fn history_detail_text(&self) -> String {
        let filtered = self.filtered_history();
        let Some(record) = filtered.get(self.history_selected).copied() else {
            return if self.history.is_empty() {
                "History is empty. Run a task in Chat or Team.".to_string()
            } else {
                "No runs match the current filter.".to_string()
            };
        };
        let mut out = format!(
            "ID: {}\nStatus: {} · {}\nProject: {}\nTask: {}\nStarted: {}\nDuration: {}\n",
            record.id,
            record.status.label(),
            record.kind.label(),
            record.project.path,
            record.task,
            record.started_at,
            record
                .duration_ms
                .map(format_duration)
                .unwrap_or_else(|| "—".to_string()),
        );
        if let Some(err) = &record.error {
            out.push_str(&format!("Error: {err}\n"));
        }
        for step in &record.steps {
            out.push_str(&format!(
                "\n## {}. {} · {} · {}\n",
                step.index,
                step.role,
                step.agent.title(),
                step.status.label()
            ));
            if let Some(resp) = &step.final_response {
                out.push_str(&format!("{resp}\n"));
            }
            if let Some(err) = &step.error {
                out.push_str(&format!("Error: {err}\n"));
            }
            if let Some(hint) = &step.hint {
                out.push_str(&format!("Hint: {hint}\n"));
            }
            if let Some(files) = &step.changes
                && !files.is_empty()
            {
                out.push_str("Modified files: ");
                out.push_str(
                    &files
                        .iter()
                        .map(|f| f.path.clone())
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                out.push('\n');
            }
            if self.history_show_diff
                && let Some(diff) = &step.diff
                && !diff.trim().is_empty()
            {
                out.push_str("\n--- diff ---\n");
                out.push_str(diff);
                if !diff.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        if let Some(merge) = &record.merge {
            out.push_str(&format!(
                "\nMerge: {} · {}\n",
                merge.strategy.label(),
                merge.status.label()
            ));
            if !merge.conflicts.is_empty() {
                out.push_str(&format!("Conflicts: {}\n", merge.conflicts.join(", ")));
            }
            if let Some(msg) = &merge.message {
                out.push_str(&format!("{msg}\n"));
            }
        }
        if let Some(changes) = &record.changes
            && !changes.is_empty()
        {
            out.push_str("\nWorking tree changes:\n");
            for change in changes {
                out.push_str(&format!("  {} {}\n", change.status, change.path));
            }
        }
        out
    }

    /// Apply a controller event to the view model.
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
                            "ready · {}",
                            status.version.as_deref().unwrap_or("version ?")
                        )
                    } else {
                        "unavailable".to_string()
                    };
                    agent.state_rgb = if status.available { GREEN } else { RED };
                    agent.detail = if let Some(err) = status.error.clone() {
                        err
                    } else if let Some(warning) = status.warning.clone() {
                        warning
                    } else {
                        format!("Command: {}", status.requested)
                    };
                    let entry = format!("{} · {}", agent.title, agent.state_label);
                    self.record_activity(entry);
                    if self.agents.iter().all(|a| !a.checking)
                        && self.status_text == CHECKING_AGENTS
                    {
                        let ready = self.agents.iter().filter(|a| a.available).count();
                        self.status_text =
                            format!("Available agents: {ready} of {}", self.agents.len());
                    }
                }
            }
            AppEvent::RunPrepared { run_id } if self.is_active(run_id) => {
                self.status_text = "Run prepared, agent starting…".to_string();
            }
            AppEvent::StepStarted { run_id, index } if self.is_active(run_id) => {
                self.status_text = format!("Running step {}…", index + 1);
                if self.active_purpose == Some(RunPurpose::Team)
                    && let Some(step) = self.team_steps.get_mut(*index)
                {
                    step.status = "running".to_string();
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
                        format!("Warning: {}", message.trim())
                    }
                    RunEvent::Stderr { line, .. } => line.trim().to_string(),
                };
            }
            AppEvent::StepFinished { run_id, step } if self.is_active(run_id) => {
                if self.active_purpose == Some(RunPurpose::Team)
                    && let Some(row) = self.team_steps.get_mut(step.index.saturating_sub(1))
                {
                    row.status = step.status.label().to_string();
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
                            .unwrap_or_else(|| step.status.label().to_string()),
                        meta: step
                            .duration_ms
                            .map(format_duration)
                            .unwrap_or_else(|| step.status.label().to_string()),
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
                let label = format!("{} · {}", record.status.label(), short_id(&record.id));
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
                                .unwrap_or_else(|| record.status.label().to_string())
                        } else {
                            record.status.label().to_string()
                        };
                        self.answer_text.clone_from(&body);
                        self.chat_lines.push(ChatLine {
                            from_user: false,
                            title: record
                                .steps
                                .last()
                                .map(|s| s.agent.title())
                                .unwrap_or("Agent response")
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
                            .unwrap_or_else(|| record.status.label().to_string());
                        self.access_result = format!(
                            "{} · {}\n{}",
                            provider.title(),
                            record.status.label(),
                            answer
                        );
                    }
                    Some(RunPurpose::Team) | None => {
                        if let Some(err) = exec_error.as_ref().or(record.error.as_ref()) {
                            self.team_lines.push(ChatLine {
                                from_user: false,
                                title: "Run error".to_string(),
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
                    Err(err) => self.status_text = format!("Failed to update trust: {err}"),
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
                        "Settings saved to .vynx/config.json".to_string()
                    } else {
                        "Settings saved. New permissions require trust — approve access in Project Trust."
                            .to_string()
                    };
                }
                Err(err) => self.status_text = format!("Failed to save settings: {err}"),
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
                                    format!("Runs in history: {}", self.history.len());
                            }
                        }
                        Err(err) => self.status_text = format!("Failed to read history: {err}"),
                    }
                }
            }
            AppEvent::WorktreesPruned { outcome } => match outcome {
                Ok(report) => {
                    self.status_text = format!(
                        "Pruned worktrees: removed {} worktrees, {} branches",
                        report.removed.len(),
                        report.removed_branches.len()
                    );
                }
                Err(err) => self.status_text = format!("Failed to prune worktrees: {err}"),
            },
            AppEvent::QuotaUpdated { provider, outcome } => {
                if let Some(row) = self
                    .quota_rows
                    .iter_mut()
                    .find(|row| row.provider == *provider)
                {
                    match outcome {
                        Ok(report) => {
                            row.state_label =
                                report.plan.clone().unwrap_or_else(|| "loaded".to_string());
                            row.state_rgb = GREEN;
                            row.summary = report
                                .windows
                                .iter()
                                .map(|w| w.format_summary(report.fetched_at))
                                .collect::<Vec<_>>()
                                .join("   |   ");
                            row.detail = report.note.clone().unwrap_or_default();
                        }
                        Err(err) => {
                            row.state_label = "unavailable".to_string();
                            row.state_rgb = AMBER;
                            row.summary.clear();
                            row.detail = err.clone();
                        }
                    }
                }
            }
            AppEvent::RunDeleted { id, outcome } => match outcome {
                Ok(()) => {
                    self.history.retain(|record| &record.id != id);
                    if self.history_selected >= self.history.len() {
                        self.history_selected = self.history.len().saturating_sub(1);
                    }
                    self.recompute_usage();
                    self.status_text = format!("Deleted run {}", short_id(id));
                }
                Err(err) => self.status_text = format!("Failed to delete run: {err}"),
            },
            AppEvent::UpdateChecked {
                outcome: Ok(Some(info)),
            } => {
                self.update_banner = format!("Update v{} available", info.latest_version);
                self.status_text = format!("New VYNX v{} available on GitHub", info.latest_version);
                self.available_update = Some(info.clone());
            }
            AppEvent::UpdateDownloaded { outcome } => {
                self.update_downloading = false;
                match outcome {
                    Ok(path) => {
                        self.update_banner = format!("Downloaded to {}", path.display());
                        self.status_text = format!("Update downloaded: {}", path.display());
                    }
                    Err(err) => {
                        self.update_banner = format!("Update failed: {err}");
                        self.status_text = format!("Update download failed: {err}");
                    }
                }
            }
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

    /// Plain-text chat transcript for `Text` rendering (with dividers).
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
        return "No messages yet.".to_string();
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

fn default_quota_rows() -> Vec<QuotaRow> {
    [ProviderId::Codex, ProviderId::Antigravity]
        .into_iter()
        .map(|provider| QuotaRow {
            provider,
            title: provider.title().to_string(),
            state_label: "not checked".to_string(),
            state_rgb: MUTED,
            summary: String::new(),
            detail: "Click Refresh quotas to query remaining quota via CLI.".to_string(),
        })
        .collect()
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
            access: step.effective_access().label().to_string(),
            status: "pending".to_string(),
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
        let expected: Vec<ProviderId> = ProviderId::ALL[1..]
            .iter()
            .copied()
            .filter(|p| p.meta().install_kind.auto_installable())
            .collect();
        assert_eq!(state.begin_install(-1), expected);
        assert!(state.begin_install(1).is_empty());
        assert!(state.begin_prompt("test").is_err());
        state.finish_install(ProviderId::Antigravity, Err("network error".into()));
        assert!(state.installing());
        assert_eq!(state.agents[1].install_error, "network error");
        for provider in &expected[1..] {
            state.finish_install(*provider, Ok("1.0.0".into()));
        }
        assert!(!state.installing());
        assert_eq!(state.begin_install(0), [ProviderId::Codex]);
        state.finish_install(ProviderId::Codex, Err("update interrupted".into()));
        assert!(state.agents[0].available);
        state.begin_prompt("test").unwrap();
        assert!(state.begin_install(2).is_empty());
    }

    #[test]
    fn background_history_preserves_status_and_ignores_stale_scope() {
        let mut state = empty_state();
        state.status_text = "Task finished".into();
        let Command::LoadHistory { project, .. } = state.history_request() else {
            panic!("expected LoadHistory");
        };
        assert_eq!(project.as_ref(), Some(&state.project));
        assert_eq!(state.status_text, "Task finished");
        state.toggle_history_scope();
        state.apply_event(&AppEvent::HistoryLoaded {
            project,
            outcome: Err("Response from previous scope".into()),
        });
        assert_eq!(state.status_text, LOADING_HISTORY);
        state.apply_event(&AppEvent::HistoryLoaded {
            project: None,
            outcome: Ok(vec![]),
        });
        assert_eq!(state.status_text, "Runs in history: 0");
    }

    #[test]
    fn activity_limits_entries_and_chat_keeps_sender() {
        let mut state = empty_state();
        assert!(state.chat_lines.is_empty());
        state.answer_text = "Old answer".into();
        state.begin_prompt("Inspect project").unwrap();
        assert!(state.chat_lines[0].from_user);
        assert!(state.answer_text.is_empty());
        for i in 0..45 {
            state.record_activity(format!("Step {i}"));
        }
        state.record_activity("Step 44".into());
        assert_eq!(state.activity.len(), 40);
        assert_eq!(state.activity[0], "Step 5");
        state.record_activity("é".repeat(600));
        assert_eq!(state.activity.last().unwrap().chars().count(), 512);
    }

    #[test]
    fn fallback_load_keeps_window_usable_and_reports_error() {
        let root = std::env::temp_dir().join(format!("vynx-studio-state-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file_path = root.join("not-a-dir");
        std::fs::write(&file_path, b"file").unwrap();
        let state = StudioViewState::load_or_fallback(&file_path, root.join("trust.json"));
        assert!(state.status_text.contains("Failed to read project config"));
        assert_eq!(state.agents.len(), ProviderId::ALL.len());
        assert_eq!(state.team_steps.len(), 3);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn chat_and_team_and_access_commands() {
        let mut state = empty_state();
        assert_eq!(state.selected_provider(), ProviderId::Codex);
        state.selected_agent = 1;
        assert_eq!(state.selected_provider(), ProviderId::Antigravity);
        assert!(state.begin_prompt("   ").is_err());

        let cmd = state
            .begin_prompt("  Describe project structure  ")
            .unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("expected StartRun");
        };
        assert_eq!(spec.purpose, RunPurpose::Chat);
        assert_eq!(spec.provider, ProviderId::Antigravity);
        assert_eq!(spec.task, "Describe project structure");
        assert!(state.busy);
        assert!(state.prompt_text.is_empty());
        assert!(state.begin_prompt("second").is_err());

        state.apply_event(&AppEvent::RunEvent {
            run_id: spec.id.clone(),
            event: RunEvent::Agent {
                provider: ProviderId::Antigravity,
                event: AgentEvent::progress("reading Cargo.toml"),
            },
        });
        assert_eq!(state.status_text, "reading Cargo.toml");

        state.apply_event(&AppEvent::RunPrepared {
            run_id: "other".to_string(),
        });
        assert_eq!(state.status_text, "reading Cargo.toml");

        state.apply_event(&AppEvent::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(RunRecord::new_pending(
                spec.id.clone(),
                RunKind::Single,
                "Describe project structure".to_string(),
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
        let cmd = state.begin_team("Run code review").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("expected StartRun")
        };
        assert_eq!(spec.purpose, RunPurpose::Team);
        assert!(spec.parallel && spec.isolated);
        assert_eq!(spec.merge, MergeStrategy::Manual);
        assert_eq!(spec.team.len(), 3);
        state.apply_event(&AppEvent::StepStarted {
            run_id: spec.id.clone(),
            index: 0,
        });
        assert_eq!(state.team_steps[0].status, "running");
        assert!(matches!(
            state.cancel_step(1),
            Some(Command::CancelStep { step: 1, .. })
        ));
        state.apply_event(&AppEvent::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(RunRecord::new_pending(
                spec.id.clone(),
                RunKind::Team,
                "Run code review".to_string(),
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
            panic!("expected StartRun")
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
                message: "OK".to_string(),
                removed: false,
            }),
        });
        assert_eq!(
            state.trust_badge().label,
            "Trust not required (safe permissions)"
        );

        let cmd = state.save_settings(
            ["gpt-5".to_string(), "gemini-2.5".to_string(), String::new()],
            AccessMode::WorkspaceWrite,
        );
        let Command::SaveConfig { config, .. } = cmd else {
            panic!("expected SaveConfig")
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
            "task".to_string(),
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
            "task",
            ProviderId::Codex,
            AccessMode::ReadOnly,
            None,
        );
        step.status = RunStatus::Succeeded;
        step.final_response = Some("done".to_string());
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
        assert!(state.history_detail_text().contains("done"));

        state.apply_event(&AppEvent::WorktreesPruned {
            outcome: Ok(PruneReport {
                removed: vec![PathBuf::from("a")],
                removed_branches: vec!["b".to_string()],
                pruned_repos: Vec::new(),
                errors: Vec::new(),
            }),
        });
        assert!(state.status_text.contains("removed 1 worktrees"));
        assert!(matches!(state.prune_worktrees(), Command::PruneWorktrees));

        let status = vynx_agents::ProviderStatus {
            provider: ProviderId::Antigravity,
            requested: "agy".to_string(),
            binary: Some("agy".to_string()),
            available: true,
            version: Some("agy 1.6.4".to_string()),
            error: None,
            login_hint: "sign in with Google".to_string(),
            warning: None,
        };
        state.apply_event(&AppEvent::ProbeFinished(Box::new(status)));
        assert_eq!(state.agents[1].state_label, "ready · agy 1.6.4");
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
        assert!(state.begin_prompt("test").is_ok());
        let cmd = state.grant_trust();
        let Command::GrantTrust { config, .. } = cmd else {
            panic!("expected GrantTrust")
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
        assert_eq!(state.model_rows().len(), ProviderId::ALL.len());

        assert!(!state.isolated);
        state.toggle_isolated();
        assert!(state.isolated);
        assert!(state.status_text.contains("worktree"));

        assert!(!state.history_all_projects);
        let cmd = state.toggle_history_scope();
        assert!(state.history_all_projects);
        let Command::LoadHistory { project, limit } = cmd else {
            panic!("expected LoadHistory");
        };
        assert!(project.is_none());
        assert_eq!(limit, 100);
        let cmd = state.toggle_history_scope();
        let Command::LoadHistory {
            project: Some(p), ..
        } = cmd
        else {
            panic!("expected LoadHistory for current project");
        };
        assert_eq!(p, state.project);

        // An event from a different history scope must not overwrite the current list.
        state.apply_event(&AppEvent::HistoryLoaded {
            project: None,
            outcome: Ok(vec![RunRecord::new_pending(
                "other".to_string(),
                RunKind::Single,
                "other project".to_string(),
                vynx_core::ProjectRef {
                    path: String::new(),
                    name: "other".to_string(),
                },
                None,
                Vec::new(),
            )]),
        });
        assert!(state.run_rows().is_empty());

        let cmd = state.begin_prompt("task").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("expected StartRun")
        };
        assert!(spec.isolated);
        assert!(matches!(
            state.cancel_run(),
            Some(Command::CancelRun { .. })
        ));
        assert!(state.status_text.contains("Stopping run"));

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

        // Trusted / Changed trust badges.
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
        assert!(badge.detail.contains("Added: full-access"));
        assert!(badge.detail.contains("Removed: none"));

        // Successful chat run with agent response.
        let cmd = state.begin_prompt("what is in the project").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("expected StartRun")
        };
        let mut step = vynx_core::StepRecord::new_pending(
            1,
            "what is in the project",
            ProviderId::Codex,
            AccessMode::ReadOnly,
            None,
        );
        step.status = RunStatus::Succeeded;
        step.final_response = Some("three crates".to_string());
        state.apply_event(&AppEvent::StepFinished {
            run_id: spec.id.clone(),
            step: Box::new(step.clone()),
        });
        assert_eq!(state.answer_text, "three crates");
        let mut record = RunRecord::new_pending(
            spec.id.clone(),
            RunKind::Single,
            "what is in the project".to_string(),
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
        assert!(state.chat_log_text().contains("three crates"));
        assert!(state.status_text.contains("succeeded"));

        // Access check finishes with response text.
        let cmd = state.begin_access_check(ProviderId::Antigravity).unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("expected StartRun")
        };
        let mut step = vynx_core::StepRecord::new_pending(
            1,
            "access",
            ProviderId::Antigravity,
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
        assert!(state.access_result.contains("Antigravity"));
        assert!(state.access_result.contains("OK"));
    }

    #[test]
    fn quota_tab_auto_refreshes_once_and_updates_rows() {
        let mut state = empty_state();
        assert!(!state.quotas_requested);
        // Opening another tab does not trigger quota fetch.
        assert!(state.on_tab_selected(TAB_HISTORY).is_none());
        // First visit to Token Stats triggers RefreshQuotas automatically.
        let cmd = state.on_tab_selected(TAB_USAGE);
        assert!(matches!(cmd, Some(Command::RefreshQuotas { .. })));
        assert!(state.quotas_requested);
        assert_eq!(state.quota_rows[0].state_label, "checking…");
        // Second visit does not re-trigger automatically.
        assert!(state.on_tab_selected(TAB_USAGE).is_none());

        state.apply_event(&AppEvent::QuotaUpdated {
            provider: ProviderId::Codex,
            outcome: Ok(vynx_agents::QuotaReport {
                provider: ProviderId::Codex,
                plan: Some("ChatGPT Plus".into()),
                note: Some("Extra credits: 10.".into()),
                windows: vec![vynx_agents::QuotaWindow {
                    id: "codex-primary".into(),
                    group: "Codex".into(),
                    label: "5 hours".into(),
                    used_percent: 20.0,
                    resets_at: Some(1_000 + 90 * 60),
                }],
                fetched_at: 1_000,
            }),
        });
        state.apply_event(&AppEvent::QuotaUpdated {
            provider: ProviderId::Antigravity,
            outcome: Err("not logged in".into()),
        });

        assert_eq!(state.quota_rows[0].state_label, "ChatGPT Plus");
        assert!(state.quota_rows[0].summary.contains("80% left"));
        assert!(state.quota_rows[0].summary.contains("resets in 1h 30m"));
        assert_eq!(state.quota_rows[0].detail, "Extra credits: 10.");

        assert_eq!(state.quota_rows[1].state_label, "unavailable");
        assert!(state.quota_rows[1].summary.is_empty());
        assert_eq!(state.quota_rows[1].detail, "not logged in");
    }

    #[test]
    fn history_diff_toggle_shows_and_hides_step_diffs() {
        let mut state = empty_state();
        let mut step = vynx_core::StepRecord::new_pending(
            1,
            "builder",
            ProviderId::Codex,
            AccessMode::WorkspaceWrite,
            None,
        );
        step.status = RunStatus::Succeeded;
        step.diff = Some("diff --git a/a.rs b/a.rs\n+fn hello() {}\n".into());
        let record = RunRecord::new_pending(
            "run-diff-1".into(),
            RunKind::Single,
            "add hello".into(),
            vynx_core::ProjectRef {
                path: "/p".into(),
                name: "p".into(),
            },
            None,
            vec![step],
        );
        state.history = vec![record];
        assert!(!state.history_show_diff);
        assert!(!state.history_detail_text().contains("+fn hello() {}"));

        state.toggle_history_diff();
        assert!(state.history_show_diff);
        let with_diff = state.history_detail_text();
        assert!(with_diff.contains("--- diff ---"), "{with_diff}");
        assert!(with_diff.contains("+fn hello() {}"), "{with_diff}");
    }

    #[test]
    fn delete_selected_run_command_and_event() {
        let mut state = empty_state();
        assert!(state.delete_selected_run().is_none());

        state.history = vec![
            RunRecord::new_pending(
                "run-a".into(),
                RunKind::Single,
                "first".into(),
                vynx_core::ProjectRef {
                    path: "/p".into(),
                    name: "p".into(),
                },
                None,
                vec![],
            ),
            RunRecord::new_pending(
                "run-b".into(),
                RunKind::Single,
                "second".into(),
                vynx_core::ProjectRef {
                    path: "/p".into(),
                    name: "p".into(),
                },
                None,
                vec![],
            ),
        ];
        state.history_selected = 1;
        let cmd = state.delete_selected_run();
        assert!(matches!(cmd, Some(Command::DeleteRun { ref id }) if id == "run-b"));

        state.apply_event(&AppEvent::RunDeleted {
            id: "run-b".into(),
            outcome: Ok(()),
        });
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].id, "run-a");
        assert_eq!(state.history_selected, 0);
        assert!(state.status_text.contains("Deleted run"));
    }

    #[test]
    fn chat_sends_prior_turns_as_context() {
        let mut state = empty_state();
        state.chat_lines.push(ChatLine {
            from_user: true,
            title: "You → Codex".into(),
            body: "What is in src/?".into(),
            meta: String::new(),
        });
        state.chat_lines.push(ChatLine {
            from_user: false,
            title: "Codex".into(),
            body: "There is main.rs.".into(),
            meta: "0.2s".into(),
        });
        let cmd = state.begin_prompt("Now add tests").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("expected StartRun");
        };
        assert!(
            spec.task.contains("## Conversation History"),
            "{}",
            spec.task
        );
        assert!(spec.task.contains("What is in src/?"), "{}", spec.task);
        assert!(spec.task.contains("There is main.rs."), "{}", spec.task);
        assert!(spec.task.ends_with("## Current Task\n\nNow add tests"));
    }

    #[test]
    fn history_filter_and_export_markdown() {
        let root = std::env::temp_dir().join(format!("vynx-studio-exp-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut state = StudioViewState::from_bundle(
            root.clone(),
            root.join("trust.json"),
            Some("demo".into()),
            (
                ProjectConfig::default(),
                BTreeMap::new(),
                None,
                TrustState::NotRequired,
            ),
        );
        let mut ok_rec = RunRecord::new_pending(
            "run-ok-1".into(),
            RunKind::Single,
            "Build alpha feature".into(),
            vynx_core::ProjectRef {
                path: root.display().to_string(),
                name: "demo".into(),
            },
            None,
            vec![],
        );
        ok_rec.status = RunStatus::Succeeded;
        let mut fail_rec = ok_rec.clone();
        fail_rec.id = "run-fail-2".into();
        fail_rec.task = "Fix beta crash".into();
        fail_rec.status = RunStatus::Failed;
        state.history = vec![ok_rec, fail_rec];

        assert_eq!(state.run_rows().len(), 2);
        state.cycle_history_status(); // Succeeded
        assert_eq!(state.history_status_label(), "Succeeded");
        assert_eq!(state.run_rows().len(), 1);
        state.cycle_history_status(); // Failed
        assert_eq!(state.history_status_label(), "Failed");
        assert_eq!(state.run_rows().len(), 1);
        assert_eq!(state.filtered_history()[0].id, "run-fail-2");

        state.cycle_history_status(); // Cancelled
        state.cycle_history_status(); // All
        state.set_history_query("ALPHA".into());
        assert_eq!(state.run_rows().len(), 1);
        assert_eq!(state.filtered_history()[0].id, "run-ok-1");

        let exported = state.export_selected_run_markdown().unwrap();
        assert!(exported.is_file());
        let body = std::fs::read_to_string(&exported).unwrap();
        assert!(body.contains("Build alpha feature"), "{body}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn team_builder_edits_and_chat_model_override() {
        let mut state = empty_state();
        assert_eq!(state.team_steps.len(), 3);
        state.cycle_team_step_agent(0);
        assert!(state.dirty_config);
        state.cycle_team_step_access(0);
        assert_eq!(state.team_steps[0].access, "workspace-write");

        state.add_team_step();
        assert_eq!(state.team_steps.len(), 4);
        state.remove_team_step(3);
        assert_eq!(state.team_steps.len(), 3);

        state.chat_model_override = "gpt-5-codex".into();
        let cmd = state.begin_prompt("Check model").unwrap();
        let Command::StartRun(spec) = cmd else {
            panic!("expected StartRun");
        };
        assert_eq!(spec.model.as_deref(), Some("gpt-5-codex"));
    }

    #[test]
    fn team_presets_model_presets_and_installed_filter() {
        let mut state = empty_state();
        assert!(!state.show_only_installed);
        state.toggle_show_only_installed();
        assert!(state.show_only_installed);
        state.toggle_show_only_installed();
        assert!(!state.show_only_installed);

        // Apply Open-source preset (index 3: Qwen -> Aider -> Kilo).
        state.apply_team_preset(3);
        assert!(state.dirty_config);
        assert_eq!(state.team_steps.len(), 3);
        assert_eq!(state.team_steps[0].agent, ProviderId::Qwen.title());
        assert_eq!(state.team_steps[1].agent, ProviderId::Aider.title());
        assert_eq!(state.team_steps[2].agent, ProviderId::Kilo.title());

        // Cycle model presets for Codex (index 0: auto -> first preset -> auto).
        state.cycle_provider_model_preset(0);
        assert_eq!(
            state.model_rows()[0].model,
            ProviderId::Codex.meta().presets[0].id
        );
        state.cycle_provider_model_preset(0);
        assert_eq!(state.model_rows()[0].model, "");
    }

    #[test]
    fn built_in_code_editor_opens_completes_and_saves() {
        let root = std::env::temp_dir().join(format!("vynx-studio-ed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut state = StudioViewState::load_or_fallback(&root, root.join("trust.json"));

        state.create_editor_file("src/demo.rs");
        assert_eq!(state.editor_active_file.as_deref(), Some("src/demo.rs"));
        assert_eq!(state.editor_language, vynx_core::editor::LanguageId::Rust);

        state.update_editor_content("fn compute_score() {}\nfn main() { comp".into());
        assert!(state.editor_dirty());
        assert!(!state.editor_completions.is_empty());
        assert_eq!(state.editor_completions[0].label, "compute_score");

        let updated = state.apply_editor_completion(0).unwrap();
        assert!(updated.ends_with("compute_score"));
        state.save_editor_file();
        assert!(!state.editor_dirty());
        assert!(
            std::fs::read_to_string(root.join("src/demo.rs"))
                .unwrap()
                .ends_with("compute_score")
        );

        let prompt = state.ask_agent_about_active_file().unwrap();
        assert!(prompt.contains("src/demo.rs"));
        assert_eq!(state.tab, TAB_CHAT);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn studio_constructor_disables_code_editor_by_default_and_toggles_theme() {
        let root =
            std::env::temp_dir().join(format!("vynx-studio-constructor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut state = empty_state();
        state.studio_profile_path = root.join("studio.json");
        state.studio_profile = vynx_core::studio_config::StudioProfile::default();

        // Code Editor is disabled by default; selecting it redirects to Chat.
        assert!(!state.studio_profile.modules.code_editor);
        assert!(!state.is_tab_enabled(TAB_EDITOR));
        state.on_tab_selected(TAB_EDITOR);
        assert_eq!(state.tab, TAB_CHAT);

        // Enabling Code Editor unlocks the tab.
        state.toggle_module("code-editor");
        assert!(state.studio_profile.modules.code_editor);
        state.on_tab_selected(TAB_EDITOR);
        assert_eq!(state.tab, TAB_EDITOR);

        // Switching theme to Light persists cleanly.
        assert!(!state.studio_profile.theme.is_light());
        state.set_light_theme(true);
        assert!(state.studio_profile.theme.is_light());

        // Minimal preset turns off Code Editor and returns to Chat.
        state.apply_studio_preset(0);
        assert!(!state.studio_profile.modules.code_editor);
        assert_eq!(state.tab, TAB_CHAT);

        let reloaded = vynx_core::studio_config::load_studio_profile(&state.studio_profile_path);
        assert!(reloaded.theme.is_light());
        assert!(!reloaded.modules.code_editor);
        let _ = std::fs::remove_dir_all(&root);
    }
}
