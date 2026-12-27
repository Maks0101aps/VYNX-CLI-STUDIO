//! Persistent modular Studio configuration (App Constructor + Theme).
//!
//! Stored in `<state_home>/studio.json` (by default `~/.vynx/studio.json`).
//! Heavy or optional workflows such as the built-in manual Code Editor are
//! **disabled by default** so fresh installations stay lean and focused on AI
//! agents until the user enables the modules they want.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::write_json_atomic;
use crate::error::VynxError;
use crate::store::state_home;

/// Studio visual theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum StudioTheme {
    #[default]
    Dark,
    Light,
}

impl StudioTheme {
    pub fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// Optional workspace modules that users can enable or disable in the
/// VYNX Studio Constructor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioModules {
    /// Manual built-in Code Editor tab (`false` by default).
    pub code_editor: bool,
    /// Multi-agent Team Orchestrator tab and controls.
    pub agent_team: bool,
    /// Task History tab and recent tasks sidebar section.
    pub task_history: bool,
    /// Token Usage & Quotas tab.
    pub token_usage: bool,
    /// Access Check tab.
    pub access_check: bool,
    /// Right-hand live details / activity pane.
    pub details_pane: bool,
}

impl Default for StudioModules {
    fn default() -> Self {
        Self {
            code_editor: false,
            agent_team: true,
            task_history: true,
            token_usage: true,
            access_check: true,
            details_pane: true,
        }
    }
}

/// One-click workspace presets for the Studio Constructor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioPreset {
    /// Clean AI chat only — no extra modules or panes.
    Minimal,
    /// Balanced AI Studio (default): team, history, usage, access; Code Editor OFF.
    Default,
    /// Full IDE workspace with the built-in Code Editor enabled.
    FullIde,
}

impl StudioPreset {
    pub const ALL: [StudioPreset; 3] = [Self::Minimal, Self::Default, Self::FullIde];

    pub fn modules(self) -> StudioModules {
        match self {
            Self::Minimal => StudioModules {
                code_editor: false,
                agent_team: false,
                task_history: false,
                token_usage: false,
                access_check: false,
                details_pane: false,
            },
            Self::Default => StudioModules::default(),
            Self::FullIde => StudioModules {
                code_editor: true,
                agent_team: true,
                task_history: true,
                token_usage: true,
                access_check: true,
                details_pane: true,
            },
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Minimal => "Minimal AI",
            Self::Default => "AI Studio (Default)",
            Self::FullIde => "Full IDE + Code",
        }
    }
}

/// User-level Studio profile persisted across projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StudioProfile {
    pub theme: StudioTheme,
    pub modules: StudioModules,
}

impl StudioProfile {
    pub fn apply_preset(&mut self, preset: StudioPreset) {
        self.modules = preset.modules();
    }

    /// Returns the name of the matching preset, or `"Custom"`.
    pub fn active_preset_label(&self) -> &'static str {
        for preset in StudioPreset::ALL {
            if self.modules == preset.modules() {
                return preset.label();
            }
        }
        "Custom"
    }
}

/// Default path for the Studio profile: `<state_home>/studio.json`.
pub fn studio_profile_path() -> PathBuf {
    state_home().join("studio.json")
}

/// Load the persisted Studio profile, falling back cleanly to defaults when
/// the file does not exist or cannot be parsed.
pub fn load_studio_profile(path: &Path) -> StudioProfile {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => StudioProfile::default(),
    }
}

/// Atomically persist the Studio profile to disk.
pub fn save_studio_profile(path: &Path, profile: &StudioProfile) -> Result<(), VynxError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_json_atomic(path, profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_disables_manual_code_editor_and_uses_dark_theme() {
        let profile = StudioProfile::default();
        assert_eq!(profile.theme, StudioTheme::Dark);
        assert!(!profile.modules.code_editor);
        assert!(profile.modules.agent_team);
        assert!(profile.modules.task_history);
        assert_eq!(profile.active_preset_label(), "AI Studio (Default)");
    }

    #[test]
    fn presets_switch_modules_and_round_trip_to_disk() {
        let dir = std::env::temp_dir().join(format!("vynx-studio-cfg-core-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("studio.json");

        let mut profile = load_studio_profile(&path);
        assert!(!profile.modules.code_editor);

        profile.apply_preset(StudioPreset::Minimal);
        assert!(!profile.modules.agent_team);
        assert!(!profile.modules.code_editor);
        assert_eq!(profile.active_preset_label(), "Minimal AI");

        profile.apply_preset(StudioPreset::FullIde);
        profile.theme = StudioTheme::Light;
        assert!(profile.modules.code_editor);
        assert_eq!(profile.active_preset_label(), "Full IDE + Code");

        save_studio_profile(&path, &profile).unwrap();
        let loaded = load_studio_profile(&path);
        assert_eq!(loaded, profile);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
