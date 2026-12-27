//! External service Connectors registry for VYNX.
//!
//! Connectors declare integrations (GitHub, Linear, Slack, Jira, Notion,
//! Postgres, Webhook, Custom) in `$VYNX_HOME/connectors.json` (global) and
//! `<project>/.vynx/connectors.json` (project). Only environment variable
//! *names* (`env_var`) are stored — VYNX never stores raw API tokens or secrets.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::VynxError;
use crate::store::state_home;

/// Supported external service connector types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectorKind {
    Github,
    Linear,
    Slack,
    Jira,
    Notion,
    Postgres,
    Webhook,
    Custom,
}

impl ConnectorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ConnectorKind::Github => "github",
            ConnectorKind::Linear => "linear",
            ConnectorKind::Slack => "slack",
            ConnectorKind::Jira => "jira",
            ConnectorKind::Notion => "notion",
            ConnectorKind::Postgres => "postgres",
            ConnectorKind::Webhook => "webhook",
            ConnectorKind::Custom => "custom",
        }
    }

    pub fn default_env_var(self) -> &'static str {
        match self {
            ConnectorKind::Github => "GITHUB_TOKEN",
            ConnectorKind::Linear => "LINEAR_API_KEY",
            ConnectorKind::Slack => "SLACK_BOT_TOKEN",
            ConnectorKind::Jira => "JIRA_API_TOKEN",
            ConnectorKind::Notion => "NOTION_API_KEY",
            ConnectorKind::Postgres => "DATABASE_URL",
            ConnectorKind::Webhook => "VYNX_WEBHOOK_URL",
            ConnectorKind::Custom => "VYNX_CONNECTOR_TOKEN",
        }
    }
}

impl FromStr for ConnectorKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "github" | "gh" => Ok(ConnectorKind::Github),
            "linear" => Ok(ConnectorKind::Linear),
            "slack" => Ok(ConnectorKind::Slack),
            "jira" => Ok(ConnectorKind::Jira),
            "notion" => Ok(ConnectorKind::Notion),
            "postgres" | "postgresql" | "pg" => Ok(ConnectorKind::Postgres),
            "webhook" => Ok(ConnectorKind::Webhook),
            "custom" => Ok(ConnectorKind::Custom),
            other => Err(format!(
                "unknown connector kind '{other}' (expected github, linear, slack, jira, notion, postgres, webhook, or custom)"
            )),
        }
    }
}

/// Configuration for a single external connector (no raw secrets stored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorConfig {
    pub kind: ConnectorKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Environment variable name holding credentials/connection string.
    pub env_var: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_true() -> bool {
    true
}

impl ConnectorConfig {
    /// Check whether the configured environment variable is set and non-empty
    /// without returning or logging the secret value.
    pub fn env_is_set(&self) -> bool {
        !self.env_var.trim().is_empty()
            && std::env::var(&self.env_var)
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
    }
}

/// On-disk connectors file (`connectors.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectorsFile {
    pub connectors: BTreeMap<String, ConnectorConfig>,
}

pub fn global_connectors_path() -> PathBuf {
    state_home().join("connectors.json")
}

pub fn project_connectors_path(project: &Path) -> PathBuf {
    project.join(".vynx").join("connectors.json")
}

pub fn validate_connector_name(name: &str) -> Result<(), VynxError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(VynxError::message(format!(
            "invalid connector name '{name}' (use letters, digits, '-', '_', '.')"
        )));
    }
    Ok(())
}

pub fn load_connectors_file(path: &Path) -> Result<ConnectorsFile, VynxError> {
    if !path.exists() {
        return Ok(ConnectorsFile::default());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| VynxError::message(format!("failed to read {}: {e}", path.display())))?;
    serde_json::from_str(&raw)
        .map_err(|e| VynxError::message(format!("invalid connectors file {}: {e}", path.display())))
}

pub fn save_connectors_file(path: &Path, file: &ConnectorsFile) -> Result<(), VynxError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(file)?;
    fs::write(path, format!("{body}\n"))?;
    Ok(())
}

pub fn load_merged_connectors(project: &Path) -> Result<ConnectorsFile, VynxError> {
    let mut merged = load_connectors_file(&global_connectors_path())?;
    let local = load_connectors_file(&project_connectors_path(project))?;
    for (name, cfg) in local.connectors {
        merged.connectors.insert(name, cfg);
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connectors_roundtrip_and_kind_parsing() {
        assert_eq!(
            "gh".parse::<ConnectorKind>().unwrap(),
            ConnectorKind::Github
        );
        assert_eq!(
            "pg".parse::<ConnectorKind>().unwrap(),
            ConnectorKind::Postgres
        );

        let mut file = ConnectorsFile::default();
        file.connectors.insert(
            "main-github".into(),
            ConnectorConfig {
                kind: ConnectorKind::Github,
                enabled: true,
                endpoint: Some("https://api.github.com".into()),
                env_var: "GITHUB_TOKEN".into(),
                description: Some("Repo PR automation".into()),
            },
        );
        let dir = std::env::temp_dir().join(format!("vynx-conn-test-{}", crate::new_run_id()));
        let path = project_connectors_path(&dir);
        save_connectors_file(&path, &file).unwrap();
        let loaded = load_connectors_file(&path).unwrap();
        assert_eq!(loaded, file);
        let _ = fs::remove_dir_all(&dir);
    }
}
