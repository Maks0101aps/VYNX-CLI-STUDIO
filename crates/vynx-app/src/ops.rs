//! Domain operations for configuration, trust, history, and worktrees.
//!
//! Functions are synchronous and fast (local JSON/git) with no channel dependencies —
//! called by both synchronous UI models (TUI) and the async `Controller` (Studio).
use std::collections::BTreeMap;
use std::path::Path;

use vynx_core::config::{
    ProjectConfig, ProviderConfig, global_config_path, load_global_config, load_project_config,
    project_config_path, resolved_providers, save_project_config,
};
use vynx_core::trust::{self, TrustState, TrustStore};
use vynx_core::worktree::{self, PruneReport};
use vynx_core::{ProviderId, RunRecord, RunStore, VynxError};

use crate::types::{SavedConfig, TrustChange};

/// Loaded project snapshot: config, merged providers, raw config bytes, and trust state.
pub type ProjectBundle = (
    ProjectConfig,
    BTreeMap<ProviderId, ProviderConfig>,
    Option<Vec<u8>>,
    TrustState,
);

/// Load project config, merge with global config, and evaluate trust.
pub fn load_project_bundle(
    project: &Path,
    trust_store_path: &Path,
) -> Result<ProjectBundle, VynxError> {
    let project_cfg = load_project_config(project)?;
    let config_original = std::fs::read(project_config_path(project)).ok();
    let global = load_global_config(&global_config_path())?;
    let configs = resolved_providers(&project_cfg, &global);
    let store = trust::load_trust_store(trust_store_path).unwrap_or_else(|_| TrustStore::default());
    let trust_state = trust::evaluate_trust(project, &project_cfg, &store);
    Ok((project_cfg, configs, config_original, trust_state))
}

/// Evaluate project trust against the trust store (corrupt/empty files do not panic).
pub fn evaluate_trust_at(
    project: &Path,
    config: &ProjectConfig,
    trust_store_path: &Path,
) -> TrustState {
    let store = trust::load_trust_store(trust_store_path).unwrap_or_else(|_| TrustStore::default());
    trust::evaluate_trust(project, config, &store)
}

/// Check whether running agents in the project is permitted by trust rules.
pub fn ensure_trusted(
    project: &Path,
    config: &ProjectConfig,
    trust_store_path: &Path,
) -> Result<(), String> {
    let store = trust::load_trust_store(trust_store_path).map_err(|e| e.to_string())?;
    let state = trust::evaluate_trust(project, config, &store);
    if state.allowed() {
        Ok(())
    } else {
        Err(format!(
            "Project is not trusted ({}). Review permissions under \"Project Trust\" and confirm access.",
            state.as_str()
        ))
    }
}

/// Grant trust to the project's current permissions and persist the store.
pub fn grant_trust(
    trust_store_path: &Path,
    project: &Path,
    config: &ProjectConfig,
) -> Result<TrustChange, VynxError> {
    let mut store = trust::load_trust_store(trust_store_path)?;
    trust::grant_trust(&mut store, project, config);
    trust::save_trust_store(trust_store_path, &store)?;
    let state = trust::evaluate_trust(project, config, &store);
    Ok(TrustChange {
        state,
        message: "Project trust granted".to_string(),
        removed: false,
    })
}

/// Revoke project trust. `removed` indicates whether trust had been previously granted.
pub fn revoke_trust(
    trust_store_path: &Path,
    project: &Path,
    config: &ProjectConfig,
) -> Result<TrustChange, VynxError> {
    let mut store = trust::load_trust_store(trust_store_path)?;
    let removed = trust::revoke_trust(&mut store, project);
    if removed {
        trust::save_trust_store(trust_store_path, &store)?;
    }
    let state = trust::evaluate_trust(project, config, &store);
    let message = if removed {
        "Trust revoked"
    } else {
        "Project was not in the trusted list"
    }
    .to_string();
    Ok(TrustChange {
        state,
        message,
        removed,
    })
}

/// Save `.vynx/config.json` if it has not been modified externally since reading.
///
/// Trust is recomputed using the explicit `trust_store_path` (not the global env).
/// Returns a human-readable error message (for UI toast display).
pub fn save_project_config_checked(
    project: &Path,
    config: &ProjectConfig,
    expected_original: Option<Vec<u8>>,
    trust_store_path: &Path,
) -> Result<SavedConfig, String> {
    let file = project_config_path(project);
    let current_bytes = std::fs::read(&file).ok();
    if current_bytes != expected_original {
        return Err(
            "File .vynx/config.json was modified externally. Switch away and back to the project to reload."
                .to_string(),
        );
    }
    save_project_config(project, config).map_err(|err| format!("Failed to save config: {err}"))?;
    let original = std::fs::read(&file).ok();
    let global = load_global_config(&global_config_path())
        .map_err(|err| format!("Failed to read global config: {err}"))?;
    let configs = resolved_providers(config, &global);
    let trust_state = evaluate_trust_at(project, config, trust_store_path);
    Ok(SavedConfig {
        config: config.clone(),
        original,
        configs,
        trust_state,
    })
}

/// List recent runs (newest first); when `project = Some(p)`, filter to project `p`.
pub fn list_history(
    store: &RunStore,
    project: Option<&Path>,
    limit: usize,
) -> Result<Vec<RunRecord>, VynxError> {
    let mut records = store.list()?;
    if let Some(project) = project {
        let path = project.to_string_lossy().into_owned();
        records.retain(|r| r.project.path == path);
    }
    records.truncate(limit);
    Ok(records)
}

/// Remove orphaned worktrees and temporary branches.
pub fn prune_worktrees(store: &RunStore) -> Result<PruneReport, VynxError> {
    worktree::prune_orphans(store, &worktree::worktrees_root(), None)
}

/// Quiet cleanup after an isolated run (errors do not fail completion).
pub fn prune_worktrees_quietly(store: &RunStore) {
    let _ = prune_worktrees(store);
}

/// Smoke tests for helpers and domain operations.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers;

    #[test]
    fn helpers_and_ops_smoke() {
        assert_eq!(
            helpers::project_name(Path::new("/tmp/demo"), &ProjectConfig::default()),
            "demo"
        );
        assert_eq!(helpers::log_slug("café!"), "café");
        assert_eq!(helpers::log_slug("!!!"), "step");
    }

    #[test]
    fn config_save_detects_external_conflict_and_trust_cycle() {
        let root = std::env::temp_dir().join(format!("vynx-app-ops-{}", vynx_core::new_run_id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let trust_path = root.join("trusted_projects.json");

        let bundle = load_project_bundle(&project, &trust_path).unwrap();
        let (mut cfg, _, original, _) = bundle;
        cfg.default_access = Some(vynx_core::AccessMode::WorkspaceWrite);
        assert!(ensure_trusted(&project, &cfg, &trust_path).is_err());

        save_project_config_checked(&project, &cfg, original, &trust_path).unwrap();
        assert!(ensure_trusted(&project, &cfg, &trust_path).is_err());

        let change = grant_trust(&trust_path, &project, &cfg).unwrap();
        assert!(change.state.allowed());
        assert!(ensure_trusted(&project, &cfg, &trust_path).is_ok());

        // External file modification blocks saving.
        std::fs::write(project_config_path(&project), b"{\"version\":1}").unwrap();
        let current = std::fs::read(project_config_path(&project)).ok();
        assert!(save_project_config_checked(&project, &cfg, None, &trust_path).is_err());
        assert!(save_project_config_checked(&project, &cfg, current, &trust_path).is_ok());

        let revoked = revoke_trust(&trust_path, &project, &cfg).unwrap();
        assert!(revoked.removed);
        assert!(!revoke_trust(&trust_path, &project, &cfg).unwrap().removed);
        std::fs::remove_dir_all(root).unwrap();
    }
}
