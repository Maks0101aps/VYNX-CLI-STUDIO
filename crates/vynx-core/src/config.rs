use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::VynxError;
use crate::model::{AccessMode, ProviderId};
use crate::roles::{RoleKind, default_access_for_role, default_team};

/// Configuration for a single CLI agent.
///
/// `binary` — command path or name (defaults to `codex` / `agy` / `opencode`).
/// `model` — optional model passed in the CLI's native format.
/// `extra_args` — additional arguments appended to the agent's command line
/// (e.g. profile selection flags).
/// `plain_text` — explicit compatibility mode: allow accepting plain stdout
/// text as the final response when the CLI does not emit structured output.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    pub binary: Option<String>,
    pub model: Option<String>,
    pub extra_args: Vec<String>,
    /// Time limit per agent step in seconds; defaults to 10 minutes if unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Compatibility mode for CLIs with legacy/plain-text output: accept stdout
    /// as plain text when no structured response is present. Defaults to `false`
    /// (treated as `invalid_response`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain_text: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ProviderConfig {
    /// Project settings take precedence over global ones; empty `extra_args` in
    /// the project config means "inherit global".
    pub fn merge(
        global: Option<&ProviderConfig>,
        project: Option<&ProviderConfig>,
    ) -> ProviderConfig {
        let binary = project
            .and_then(|cfg| cfg.binary.clone())
            .or_else(|| global.and_then(|cfg| cfg.binary.clone()));
        let model = project
            .and_then(|cfg| cfg.model.clone())
            .or_else(|| global.and_then(|cfg| cfg.model.clone()));
        let extra_args = match project {
            Some(cfg) if !cfg.extra_args.is_empty() => cfg.extra_args.clone(),
            _ => global.map(|cfg| cfg.extra_args.clone()).unwrap_or_default(),
        };
        let timeout_secs = project
            .and_then(|cfg| cfg.timeout_secs)
            .or_else(|| global.and_then(|cfg| cfg.timeout_secs));
        // Compatibility mode relaxes strict validation; enabled if requested
        // by either the project or global config.
        let plain_text = project.map(|cfg| cfg.plain_text).unwrap_or(false)
            || global.map(|cfg| cfg.plain_text).unwrap_or(false);
        ProviderConfig {
            binary,
            model,
            extra_args,
            timeout_secs,
            plain_text,
        }
    }
}

/// Global settings: `~/.vynx/config.json` (or `$VYNX_HOME/config.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalConfig {
    pub providers: BTreeMap<ProviderId, ProviderConfig>,
}

/// A single role step in `.vynx/config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamStepConfig {
    /// Role kind: planner, builder, reviewer, fixer, or custom.
    pub role: RoleKind,
    /// Custom display name for `custom` role (optional for built-in roles).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub agent: ProviderId,
    /// Access mode; defaults to the safe default for the role if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<AccessMode>,
    /// Custom instructions for the role. Required for `custom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl TeamStepConfig {
    pub fn new(role: RoleKind, agent: ProviderId, access: AccessMode) -> Self {
        Self {
            role,
            name: None,
            agent,
            access: Some(access),
            instructions: None,
        }
    }

    /// Step name used in history and output.
    pub fn effective_name(&self) -> String {
        match self.role {
            RoleKind::Custom => self
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("custom")
                .to_string(),
            other => other.as_str().to_string(),
        }
    }

    pub fn effective_access(&self) -> AccessMode {
        self.access
            .unwrap_or_else(|| default_access_for_role(self.role))
    }
}

/// Project settings: `<project>/.vynx/config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Default access mode for `vynx run` when `--access` is not passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_access: Option<AccessMode>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<ProviderId, ProviderConfig>,
    /// Ordered team steps. `None` uses the default team (planner → builder → reviewer).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<Vec<TeamStepConfig>>,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            version: 1,
            name: None,
            default_access: None,
            providers: BTreeMap::new(),
            team: None,
        }
    }
}

impl ProjectConfig {
    /// Template generated by `vynx init`.
    pub fn template() -> Self {
        let providers = ProviderId::ALL
            .into_iter()
            .map(|provider| (provider, ProviderConfig::default()))
            .collect();
        Self {
            version: 1,
            name: None,
            default_access: Some(AccessMode::ReadOnly),
            providers,
            team: Some(default_team()),
        }
    }

    /// Validate semantic constraints of the configuration.
    pub fn validate(&self, path: &Path) -> Result<(), VynxError> {
        let fail = |message: String| VynxError::Config {
            path: path.to_path_buf(),
            message,
        };

        if self.version != 1 {
            return Err(fail(format!(
                "unsupported config version {} (expected 1)",
                self.version
            )));
        }
        if let Some(name) = &self.name
            && name.trim().is_empty()
        {
            return Err(fail("field `name` cannot be empty".into()));
        }
        for (provider, cfg) in &self.providers {
            if let Some(binary) = &cfg.binary
                && binary.trim().is_empty()
            {
                return Err(fail(format!("providers.{provider}.binary cannot be empty")));
            }
            if let Some(model) = &cfg.model
                && model.trim().is_empty()
            {
                return Err(fail(format!("providers.{provider}.model cannot be empty")));
            }
            if cfg.timeout_secs == Some(0) {
                return Err(fail(format!(
                    "providers.{provider}.timeout_secs must be greater than 0 seconds"
                )));
            }
        }
        if let Some(team) = &self.team {
            if team.is_empty() {
                return Err(fail(
                    "`team` is empty: add at least one step or remove `team` to use the default team".into(),
                ));
            }
            for (index, step) in team.iter().enumerate() {
                let number = index + 1;
                if step.role == RoleKind::Custom {
                    match step.instructions.as_deref().map(str::trim) {
                        Some(text) if !text.is_empty() => {}
                        _ => {
                            return Err(fail(format!(
                                "step {number} (custom): field `instructions` is required and cannot be empty"
                            )));
                        }
                    }
                }
                if let Some(text) = &step.instructions
                    && text.trim().is_empty()
                {
                    return Err(fail(format!(
                        "step {number} ({}): field `instructions` cannot be empty",
                        step.effective_name()
                    )));
                }
                if let Some(name) = &step.name
                    && name.trim().is_empty()
                {
                    return Err(fail(format!("step {number}: field `name` cannot be empty")));
                }
            }
        }
        Ok(())
    }

    /// Effective team: from project config or the built-in default.
    pub fn effective_team(&self) -> Vec<TeamStepConfig> {
        self.team.clone().unwrap_or_else(default_team)
    }
}

/// Global config path: `$VYNX_HOME/config.json` or `~/.vynx/config.json`.
pub fn global_config_path() -> PathBuf {
    crate::store::state_home().join("config.json")
}

/// Project config path.
pub fn project_config_path(project: &Path) -> PathBuf {
    project.join(".vynx").join("config.json")
}

/// Load global config. A missing file returns empty defaults.
pub fn load_global_config(path: &Path) -> Result<GlobalConfig, VynxError> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let config: GlobalConfig =
                serde_json::from_str(&text).map_err(|err| VynxError::Config {
                    path: path.to_path_buf(),
                    message: format!("invalid JSON: {err}"),
                })?;
            for (provider, cfg) in &config.providers {
                if cfg.binary.as_deref().is_some_and(|b| b.trim().is_empty()) {
                    return Err(VynxError::Config {
                        path: path.to_path_buf(),
                        message: format!("providers.{provider}.binary cannot be empty"),
                    });
                }
                if cfg.model.as_deref().is_some_and(|m| m.trim().is_empty()) {
                    return Err(VynxError::Config {
                        path: path.to_path_buf(),
                        message: format!("providers.{provider}.model cannot be empty"),
                    });
                }
                if cfg.timeout_secs == Some(0) {
                    return Err(VynxError::Config {
                        path: path.to_path_buf(),
                        message: format!(
                            "providers.{provider}.timeout_secs must be greater than 0 seconds"
                        ),
                    });
                }
            }
            Ok(config)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(GlobalConfig::default()),
        Err(err) => Err(VynxError::Config {
            path: path.to_path_buf(),
            message: format!("failed to read file: {err}"),
        }),
    }
}

/// Load project config. A missing file returns defaults.
pub fn load_project_config(project: &Path) -> Result<ProjectConfig, VynxError> {
    let path = project_config_path(project);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let config: ProjectConfig =
                serde_json::from_str(&text).map_err(|err| VynxError::Config {
                    path: path.clone(),
                    message: format!("invalid JSON: {err}"),
                })?;
            config.validate(&path)?;
            Ok(config)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(ProjectConfig::default()),
        Err(err) => Err(VynxError::Config {
            path,
            message: format!("failed to read file: {err}"),
        }),
    }
}

/// Atomically write a JSON file via a sibling temporary file.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), VynxError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut data = serde_json::to_vec_pretty(value)?;
    data.push(b'\n');
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, &data)?;
    if let Err(err) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            if path.exists() {
                let _ = fs::remove_file(path);
                if fs::rename(&tmp, path).is_ok() {
                    return Ok(());
                }
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

/// Save project config (used by `vynx init`).
pub fn save_project_config(project: &Path, config: &ProjectConfig) -> Result<(), VynxError> {
    let path = project_config_path(project);
    config.validate(&path)?;
    write_json_atomic(&path, config)
}

/// Merge global and project settings for each provider.
pub fn resolved_providers(
    project: &ProjectConfig,
    global: &GlobalConfig,
) -> BTreeMap<ProviderId, ProviderConfig> {
    ProviderId::ALL
        .into_iter()
        .map(|provider| {
            let merged = ProviderConfig::merge(
                global.providers.get(&provider),
                project.providers.get(&provider),
            );
            (provider, merged)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::RoleKind;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vynx-core-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn merge_prefers_project_values() {
        let global = ProviderConfig {
            binary: Some("/global/codex".into()),
            model: Some("global-model".into()),
            extra_args: vec!["--global".into()],
            timeout_secs: Some(120),
            plain_text: true,
        };
        let project = ProviderConfig {
            binary: None,
            model: Some("project-model".into()),
            extra_args: vec![],
            timeout_secs: None,
            plain_text: false,
        };
        let merged = ProviderConfig::merge(Some(&global), Some(&project));
        assert_eq!(merged.binary.as_deref(), Some("/global/codex"));
        assert_eq!(merged.model.as_deref(), Some("project-model"));
        assert_eq!(merged.extra_args, vec!["--global".to_string()]);
        assert_eq!(merged.timeout_secs, Some(120));
        assert!(merged.plain_text);

        let project_with_args = ProviderConfig {
            binary: Some("/project/codex".into()),
            model: None,
            extra_args: vec!["--project".into()],
            timeout_secs: Some(30),
            plain_text: true,
        };
        let merged = ProviderConfig::merge(Some(&global), Some(&project_with_args));
        assert_eq!(merged.binary.as_deref(), Some("/project/codex"));
        assert_eq!(merged.model.as_deref(), Some("global-model"));
        assert_eq!(merged.extra_args, vec!["--project".to_string()]);
        assert_eq!(merged.timeout_secs, Some(30));
        assert!(merged.plain_text);

        // When neither config enables compatibility mode, it stays disabled.
        let merged = ProviderConfig::merge(None, None);
        assert!(!merged.plain_text);
    }

    #[test]
    fn template_is_valid_and_has_default_chain() {
        let dir = temp_dir("template");
        let template = ProjectConfig::template();
        template.validate(&project_config_path(&dir)).unwrap();
        let json = serde_json::to_value(&template).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(json["default_access"], "read-only");
        assert_eq!(json["team"][0]["role"], "planner");
        assert_eq!(json["team"][0]["agent"], "antigravity");
        assert_eq!(json["team"][0]["access"], "read-only");
        assert_eq!(json["team"][1]["role"], "builder");
        assert_eq!(json["team"][1]["agent"], "codex");
        assert_eq!(json["team"][1]["access"], "workspace-write");
        assert_eq!(json["team"][2]["role"], "reviewer");
        assert_eq!(json["team"][2]["agent"], "opencode");
        assert_eq!(json["team"][2]["access"], "read-only");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_missing_project_config_is_default() {
        let dir = temp_dir("missing");
        let cfg = load_project_config(&dir).unwrap();
        assert_eq!(cfg, ProjectConfig::default());
        assert_eq!(cfg.effective_team(), default_team());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_and_load_project_config_roundtrip() {
        let dir = temp_dir("roundtrip");
        let cfg = ProjectConfig::template();
        save_project_config(&dir, &cfg).unwrap();
        let loaded = load_project_config(&dir).unwrap();
        assert_eq!(loaded, cfg);
        assert!(project_config_path(&dir).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_configs_are_rejected_with_clear_errors() {
        let dir = temp_dir("invalid");
        let path = project_config_path(&dir);

        let cfg = ProjectConfig {
            team: Some(vec![]),
            ..Default::default()
        };
        let err = cfg.validate(&path).unwrap_err().to_string();
        assert!(err.contains("team"), "{err}");

        let cfg = ProjectConfig {
            team: Some(vec![TeamStepConfig {
                role: RoleKind::Custom,
                name: Some("security".into()),
                agent: ProviderId::Opencode,
                access: None,
                instructions: None,
            }]),
            ..Default::default()
        };
        let err = cfg.validate(&path).unwrap_err().to_string();
        assert!(err.contains("instructions"), "{err}");

        let cfg = ProjectConfig {
            version: 2,
            ..Default::default()
        };
        let err = cfg.validate(&path).unwrap_err().to_string();
        assert!(err.contains("version"), "{err}");

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"version": 1, "team": [{"role":"planner","agent":"codex","access":"read-only"}]}"#,
        )
        .unwrap();
        // Unknown fields must be rejected instead of silently ignored.
        fs::write(
            &path,
            r#"{"version": 1, "team": [{"role":"planner","agent":"codex","acces":"read-only"}]}"#,
        )
        .unwrap();
        let err = load_project_config(&dir).unwrap_err().to_string();
        assert!(err.contains("acces"), "{err}");

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn custom_role_access_defaults_to_read_only() {
        let step = TeamStepConfig {
            role: RoleKind::Custom,
            name: Some("Auditor".into()),
            agent: ProviderId::Codex,
            access: None,
            instructions: Some("Check dependencies".into()),
        };
        assert_eq!(step.effective_access(), AccessMode::ReadOnly);
        assert_eq!(step.effective_name(), "Auditor");
    }
}
