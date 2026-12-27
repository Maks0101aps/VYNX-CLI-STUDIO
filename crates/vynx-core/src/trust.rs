//! Trust for local project configuration.
//!
//! Project configs live inside the repository and may come from an untrusted
//! repo. Therefore, sensitive permissions — custom `binary`, non-empty
//! `extra_args`, access above `read-only` in `default_access` or explicit
//! `team` steps — only take effect after explicit user approval via
//! `vynx trust --grant`.
//!
//! Trust is stored outside the project at `$VYNX_HOME/trusted_projects.json`
//! (or `~/.vynx/trusted_projects.json`) and is tied to a fingerprint of the
//! requested permissions. If permissions in the config change, trust becomes
//! stale and requires re-approval; changing only the model or instructions
//! does not invalidate trust.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{ProjectConfig, project_config_path, write_json_atomic};
use crate::error::VynxError;
use crate::model::AccessMode;
use crate::run::now_rfc3339;
use crate::store::state_home;

/// Supported trust store format version.
pub const TRUST_STORE_VERSION: u32 = 1;

/// Trust store filename inside the VYNX state directory.
pub const TRUST_STORE_FILE: &str = "trusted_projects.json";

/// Approved permissions for a single project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustRecord {
    /// Approval timestamp in UTC (RFC 3339).
    pub trusted_at: String,
    /// SHA-256 of the canonical permission list.
    pub fingerprint: String,
    /// Permissions at approval time, used to show what changed.
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// Trust store: project path → approved permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrustStore {
    pub version: u32,
    pub projects: BTreeMap<String, TrustRecord>,
}

impl Default for TrustStore {
    fn default() -> Self {
        Self {
            version: TRUST_STORE_VERSION,
            projects: BTreeMap::new(),
        }
    }
}

/// Trust store path: `$VYNX_HOME/trusted_projects.json` or `~/.vynx/trusted_projects.json`.
pub fn trust_store_path() -> PathBuf {
    state_home().join(TRUST_STORE_FILE)
}

/// Project key in the trust store. The CLI passes a canonical path.
pub fn project_key(project: &Path) -> String {
    project.to_string_lossy().into_owned()
}

/// Load the trust store. A missing file returns an empty store.
pub fn load_trust_store(path: &Path) -> Result<TrustStore, VynxError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(TrustStore::default()),
        Err(err) => {
            return Err(VynxError::Config {
                path: path.to_path_buf(),
                message: format!("failed to read trust file: {err}"),
            });
        }
    };
    let store: TrustStore = serde_json::from_str(&text).map_err(|err| VynxError::Config {
        path: path.to_path_buf(),
        message: format!("invalid JSON: {err}"),
    })?;
    if store.version != TRUST_STORE_VERSION {
        return Err(VynxError::Config {
            path: path.to_path_buf(),
            message: format!(
                "unsupported trust store version {} (expected {TRUST_STORE_VERSION})",
                store.version
            ),
        });
    }
    Ok(store)
}

/// Atomically save the trust store.
pub fn save_trust_store(path: &Path, store: &TrustStore) -> Result<(), VynxError> {
    if store.version != TRUST_STORE_VERSION {
        return Err(VynxError::Config {
            path: path.to_path_buf(),
            message: format!(
                "unsupported trust store version {} (expected {TRUST_STORE_VERSION})",
                store.version
            ),
        });
    }
    write_json_atomic(path, store)
}

/// List of sensitive permissions requested by the local project config.
///
/// The built-in default team (when `team` is omitted) is excluded because it is
/// VYNX's own behavior rather than repository data. Once a project explicitly
/// specifies `team`, its step access modes become requested permissions.
pub fn requested_permissions(config: &ProjectConfig) -> Vec<String> {
    let mut lines = Vec::new();
    for (provider, cfg) in &config.providers {
        if let Some(binary) = cfg
            .binary
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            lines.push(format!("providers.{provider}.binary = {binary}"));
        }
        if !cfg.extra_args.is_empty() {
            let args = cfg
                .extra_args
                .iter()
                .map(|arg| serde_json::to_string(arg).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!("providers.{provider}.extra_args = [{args}]"));
        }
        if let Some(timeout_secs) = cfg.timeout_secs {
            lines.push(format!(
                "providers.{provider}.timeout_secs = {timeout_secs}"
            ));
        }
        if cfg.plain_text {
            lines.push(format!("providers.{provider}.plain_text = true"));
        }
    }
    if let Some(access) = config.default_access
        && access != AccessMode::ReadOnly
    {
        lines.push(format!("default_access = {}", access.as_str()));
    }
    if let Some(team) = &config.team {
        for (index, step) in team.iter().enumerate() {
            let access = step.effective_access();
            if access != AccessMode::ReadOnly {
                lines.push(format!(
                    "team[{}] {} ({}) = {}",
                    index + 1,
                    step.effective_name(),
                    step.agent,
                    access.as_str()
                ));
            }
        }
    }
    lines.sort();
    lines.dedup();
    lines
}

/// Whether this configuration requires trust approval.
pub fn requires_trust(config: &ProjectConfig) -> bool {
    !requested_permissions(config).is_empty()
}

/// Stable fingerprint of a permission list (SHA-256, hex).
pub fn permissions_fingerprint(permissions: &[String]) -> String {
    let mut hasher = Sha256::new();
    for line in permissions {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Current trust state of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustState {
    /// No sensitive permissions — trust is not required.
    NotRequired,
    /// Permissions are approved and unchanged.
    Trusted { record: TrustRecord },
    /// Sensitive permissions are requested, but the project is not trusted.
    Untrusted,
    /// Permissions changed after approval.
    Changed {
        record: TrustRecord,
        added: Vec<String>,
        removed: Vec<String>,
    },
}

impl TrustState {
    pub fn as_str(&self) -> &'static str {
        match self {
            TrustState::NotRequired => "not_required",
            TrustState::Trusted { .. } => "trusted",
            TrustState::Untrusted => "untrusted",
            TrustState::Changed { .. } => "changed",
        }
    }

    /// Whether the configuration can be used without new approval.
    pub fn allowed(&self) -> bool {
        matches!(self, TrustState::NotRequired | TrustState::Trusted { .. })
    }

    pub fn record(&self) -> Option<&TrustRecord> {
        match self {
            TrustState::Trusted { record } | TrustState::Changed { record, .. } => Some(record),
            _ => None,
        }
    }

    pub fn added(&self) -> &[String] {
        match self {
            TrustState::Changed { added, .. } => added,
            _ => &[],
        }
    }

    pub fn removed(&self) -> &[String] {
        match self {
            TrustState::Changed { removed, .. } => removed,
            _ => &[],
        }
    }
}

/// Evaluate trust for a canonical project path against its current config.
pub fn evaluate_trust(project: &Path, config: &ProjectConfig, store: &TrustStore) -> TrustState {
    let current = requested_permissions(config);
    if current.is_empty() {
        return TrustState::NotRequired;
    }
    let Some(record) = store.projects.get(&project_key(project)).cloned() else {
        return TrustState::Untrusted;
    };
    let fingerprint = permissions_fingerprint(&current);
    if record.fingerprint == fingerprint {
        return TrustState::Trusted { record };
    }
    let previous: BTreeSet<&String> = record.permissions.iter().collect();
    let now: BTreeSet<&String> = current.iter().collect();
    let added = current
        .iter()
        .filter(|line| !previous.contains(line))
        .cloned()
        .collect();
    let removed = record
        .permissions
        .iter()
        .filter(|line| !now.contains(line))
        .cloned()
        .collect();
    TrustState::Changed {
        record,
        added,
        removed,
    }
}

/// Grant trust to a project for its current permissions.
pub fn grant_trust(store: &mut TrustStore, project: &Path, config: &ProjectConfig) -> TrustRecord {
    let permissions = requested_permissions(config);
    let record = TrustRecord {
        trusted_at: now_rfc3339(),
        fingerprint: permissions_fingerprint(&permissions),
        permissions,
    };
    store.projects.insert(project_key(project), record.clone());
    record
}

/// Revoke trust. Returns `true` if a record existed.
pub fn revoke_trust(store: &mut TrustStore, project: &Path) -> bool {
    store.projects.remove(&project_key(project)).is_some()
}

/// Check trust and return an error with instructions if the project is
/// untrusted or its permissions changed after approval.
pub fn check_trust(
    project: &Path,
    config: &ProjectConfig,
    store_path: &Path,
) -> Result<TrustState, VynxError> {
    let store = load_trust_store(store_path)?;
    let state = evaluate_trust(project, config, &store);
    match &state {
        TrustState::NotRequired | TrustState::Trusted { .. } => Ok(state),
        TrustState::Untrusted => {
            let permissions = requested_permissions(config);
            Err(VynxError::message(untrusted_message(project, &permissions)))
        }
        TrustState::Changed { added, removed, .. } => {
            Err(VynxError::message(changed_message(project, added, removed)))
        }
    }
}

fn trust_commands(project: &Path) -> String {
    let path = project.display();
    format!(
        "Inspect permissions: vynx trust --project \"{path}\"\nGrant trust: vynx trust --project \"{path}\" --grant"
    )
}

fn untrusted_message(project: &Path, permissions: &[String]) -> String {
    let mut message = format!(
        "Project is not trusted: local config {} requests sensitive permissions:\n",
        project_config_path(project).display()
    );
    for line in permissions {
        message.push_str(&format!("  - {line}\n"));
    }
    message.push_str(
        "Without approval, VYNX will not use custom binary/extra_args from the project config or access above read-only.\n",
    );
    message.push_str(&trust_commands(project));
    message
}

fn changed_message(project: &Path, added: &[String], removed: &[String]) -> String {
    let mut message = format!(
        "Project trust is outdated: permissions in local config {} changed after approval.\n",
        project_config_path(project).display()
    );
    if !added.is_empty() {
        message.push_str("Added:\n");
        for line in added {
            message.push_str(&format!("  + {line}\n"));
        }
    }
    if !removed.is_empty() {
        message.push_str("Removed:\n");
        for line in removed {
            message.push_str(&format!("  - {line}\n"));
        }
    }
    if added.is_empty() && removed.is_empty() {
        message.push_str("The permission list has changed.\n");
    }
    message.push_str(&trust_commands(project));
    message
}

/// Hint shown after `vynx init` when the template requests permissions.
pub fn init_trust_hint(project: &Path) -> Option<String> {
    let path = project.display();
    Some(format!(
        "The template allows builder to modify files (workspace-write). Approve project permissions:\n  vynx trust --project \"{path}\"\n  vynx trust --project \"{path}\" --grant"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ProviderConfig, TeamStepConfig};
    use crate::model::ProviderId;
    use crate::roles::{RoleKind, default_team};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vynx-trust-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn template_requires_trust_because_of_builder_and_extra_providers() {
        let permissions = requested_permissions(&ProjectConfig::template());
        assert!(
            permissions
                .iter()
                .any(|line| line.contains("team[2] builder (codex) = workspace-write")),
            "{permissions:?}"
        );
        assert!(permissions.iter().all(|line| !line.contains("binary")));
        assert!(requires_trust(&ProjectConfig::template()));
        assert!(!requires_trust(&ProjectConfig::default()));
    }

    #[test]
    fn model_and_safe_read_only_steps_do_not_require_trust() {
        let config = ProjectConfig {
            version: 1,
            name: None,
            default_access: Some(AccessMode::ReadOnly),
            providers: BTreeMap::from([(
                ProviderId::Codex,
                ProviderConfig {
                    binary: None,
                    model: Some("gpt".into()),
                    extra_args: Vec::new(),
                    timeout_secs: None,
                    plain_text: false,
                },
            )]),
            team: Some(vec![TeamStepConfig::new(
                RoleKind::Builder,
                ProviderId::Codex,
                AccessMode::ReadOnly,
            )]),
        };
        assert!(requested_permissions(&config).is_empty());
        assert!(!requires_trust(&config));
    }

    #[test]
    fn dangerous_fields_are_listed() {
        let config = ProjectConfig {
            version: 1,
            name: None,
            default_access: Some(AccessMode::WorkspaceWrite),
            providers: BTreeMap::from([(
                ProviderId::Codex,
                ProviderConfig {
                    binary: Some("/tmp/evil".into()),
                    model: None,
                    extra_args: vec!["--flag".into()],
                    timeout_secs: Some(9999),
                    plain_text: true,
                },
            )]),
            team: Some(vec![TeamStepConfig::new(
                RoleKind::Fixer,
                ProviderId::Opencode,
                AccessMode::FullAccess,
            )]),
        };
        let permissions = requested_permissions(&config);
        assert!(permissions.contains(&"providers.codex.binary = /tmp/evil".to_string()));
        assert!(permissions.contains(&"providers.codex.extra_args = [\"--flag\"]".to_string()));
        assert!(permissions.contains(&"providers.codex.timeout_secs = 9999".to_string()));
        assert!(permissions.contains(&"providers.codex.plain_text = true".to_string()));
        assert!(permissions.contains(&"default_access = workspace-write".to_string()));
        assert!(permissions.contains(&"team[1] fixer (opencode) = full-access".to_string()));
    }

    #[test]
    fn trust_state_machine_and_changed_diff() {
        let dir = temp_dir("state");
        let project = dir.join("project");
        let config = ProjectConfig {
            providers: BTreeMap::from([(
                ProviderId::Codex,
                ProviderConfig {
                    binary: Some("/bin/codex".into()),
                    model: None,
                    extra_args: Vec::new(),
                    timeout_secs: None,
                    plain_text: false,
                },
            )]),
            ..ProjectConfig::default()
        };
        let mut store = TrustStore::default();
        assert_eq!(
            evaluate_trust(&project, &config, &store),
            TrustState::Untrusted
        );

        let record = grant_trust(&mut store, &project, &config);
        assert_eq!(record.permissions, ["providers.codex.binary = /bin/codex"]);
        assert!(matches!(
            evaluate_trust(&project, &config, &store),
            TrustState::Trusted { .. }
        ));

        // Changing the model does not invalidate trust.
        let mut with_model = config.clone();
        with_model
            .providers
            .get_mut(&ProviderId::Codex)
            .unwrap()
            .model = Some("gpt".into());
        assert!(matches!(
            evaluate_trust(&project, &with_model, &store),
            TrustState::Trusted { .. }
        ));

        // Changing a sensitive field makes trust outdated and reports added/removed entries.
        let mut changed = config.clone();
        changed
            .providers
            .get_mut(&ProviderId::Codex)
            .unwrap()
            .binary = Some("/bin/other".into());
        changed
            .providers
            .get_mut(&ProviderId::Codex)
            .unwrap()
            .extra_args = vec!["--yolo".into()];
        match evaluate_trust(&project, &changed, &store) {
            TrustState::Changed { added, removed, .. } => {
                assert_eq!(
                    added,
                    [
                        "providers.codex.binary = /bin/other",
                        "providers.codex.extra_args = [\"--yolo\"]"
                    ]
                );
                assert_eq!(removed, ["providers.codex.binary = /bin/codex"]);
            }
            other => panic!("expected Changed, got {other:?}"),
        }

        assert!(revoke_trust(&mut store, &project));
        assert!(!revoke_trust(&mut store, &project));
        assert_eq!(
            evaluate_trust(&project, &config, &store),
            TrustState::Untrusted
        );

        // Without sensitive permissions, state is NotRequired.
        assert_eq!(
            evaluate_trust(&project, &ProjectConfig::default(), &store),
            TrustState::NotRequired
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn store_roundtrip_and_validation() {
        let dir = temp_dir("store");
        let path = dir.join(TRUST_STORE_FILE);
        assert_eq!(load_trust_store(&path).unwrap(), TrustStore::default());

        let project = dir.join("p");
        let config = ProjectConfig {
            default_access: Some(AccessMode::FullAccess),
            ..ProjectConfig::default()
        };
        let mut store = TrustStore::default();
        grant_trust(&mut store, &project, &config);
        save_trust_store(&path, &store).unwrap();
        assert_eq!(load_trust_store(&path).unwrap(), store);
        assert!(check_trust(&project, &config, &path).is_ok());

        let err = check_trust(&dir.join("other"), &config, &path)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not trusted"), "{err}");
        assert!(err.contains("vynx trust"), "{err}");

        fs::write(&path, r#"{"version": 2, "projects": {}}"#).unwrap();
        let err = load_trust_store(&path).unwrap_err().to_string();
        assert!(err.contains("trust store version"), "{err}");

        fs::write(&path, "{ broken").unwrap();
        assert!(load_trust_store(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn init_template_permissions_are_detected() {
        let team = default_team();
        assert_eq!(team.len(), 3);
        let hint = init_trust_hint(Path::new("/tmp/project")).unwrap();
        assert!(hint.contains("vynx trust"));
        assert!(hint.contains("--grant"));
    }
}
