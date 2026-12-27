//! Shared small helpers previously scattered across `vynx-cli` and the TUI.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use vynx_core::config::{ProjectConfig, ProviderConfig};
use vynx_core::{ProviderId, VynxError};

/// Verify the project directory exists and return its canonical path without
/// the Windows verbatim prefix (`\\?\`).
pub fn canonical_project(path: &Path) -> Result<PathBuf, VynxError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let canonical = dunce::canonicalize(&absolute).map_err(|_| VynxError::ProjectNotFound {
        path: path.to_path_buf(),
    })?;
    if !canonical.is_dir() {
        return Err(VynxError::ProjectNotDir {
            path: path.to_path_buf(),
        });
    }
    Ok(canonical)
}

/// Project name: `config.name`, falling back to the directory name, then `"project"`.
pub fn project_name(project: &Path, config: &ProjectConfig) -> String {
    if let Some(name) = config
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return name.to_string();
    }
    project
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("project")
        .to_string()
}

/// Effective provider configuration from the already-merged `configs` map.
pub fn provider_cfg(
    configs: &BTreeMap<ProviderId, ProviderConfig>,
    provider: ProviderId,
) -> ProviderConfig {
    configs.get(&provider).cloned().unwrap_or_default()
}

/// Safe log directory suffix `steps/NN-<slug>` (preserves Unicode letters).
///
/// Differs from `worktree::safe_slug` (ASCII-only), which is used for
/// git branch names.
pub fn log_slug(text: &str) -> String {
    let slug: String = text
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "step".to_string()
    } else {
        trimmed.to_string()
    }
}
