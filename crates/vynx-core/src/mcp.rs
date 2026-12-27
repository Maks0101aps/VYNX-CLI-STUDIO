//! Model Context Protocol (MCP) server registry for VYNX.
//!
//! Server definitions live in `$VYNX_HOME/mcp.json` (global) and
//! `<project>/.vynx/mcp.json` (project). Following VYNX's zero-secret rule,
//! only environment variable *names* are stored (`env_keys`), never secret values.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::VynxError;
use crate::store::state_home;

/// Transport configuration for an MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum McpTransport {
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        /// Environment variable names forwarded from the user's shell (never raw values).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env_keys: Vec<String>,
    },
    Http {
        url: String,
        /// Environment variable names for auth headers (never raw values).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        header_env_keys: Vec<String>,
    },
}

/// Definition of a single MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub transport: McpTransport,
}

fn default_true() -> bool {
    true
}

/// On-disk MCP configuration file (`mcp.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    #[serde(rename = "mcpServers")]
    pub servers: BTreeMap<String, McpServerConfig>,
}

pub fn global_mcp_path() -> PathBuf {
    state_home().join("mcp.json")
}

pub fn project_mcp_path(project: &Path) -> PathBuf {
    project.join(".vynx").join("mcp.json")
}

pub fn validate_server_name(name: &str) -> Result<(), VynxError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(VynxError::message(format!(
            "invalid MCP server name '{name}' (use letters, digits, '-', '_', '.')"
        )));
    }
    Ok(())
}

pub fn load_mcp_file(path: &Path) -> Result<McpConfig, VynxError> {
    if !path.exists() {
        return Ok(McpConfig::default());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| VynxError::message(format!("failed to read {}: {e}", path.display())))?;
    serde_json::from_str(&raw)
        .map_err(|e| VynxError::message(format!("invalid MCP config {}: {e}", path.display())))
}

pub fn save_mcp_file(path: &Path, config: &McpConfig) -> Result<(), VynxError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(config)?;
    fs::write(path, format!("{body}\n"))?;
    Ok(())
}

/// Merge global and project MCP configs (project entries override global entries by name).
pub fn load_merged_mcp(project: &Path) -> Result<McpConfig, VynxError> {
    let mut merged = load_mcp_file(&global_mcp_path())?;
    let local = load_mcp_file(&project_mcp_path(project))?;
    for (name, cfg) in local.servers {
        merged.servers.insert(name, cfg);
    }
    Ok(merged)
}

impl McpConfig {
    /// Export enabled MCP servers in the standard `{"mcpServers": {...}}` JSON format
    /// accepted by Claude Code, WorkBuddy, OpenCode, and other MCP-compatible CLIs.
    pub fn export_standard_json(&self) -> Value {
        let mut map = Map::new();
        for (name, server) in &self.servers {
            if !server.enabled {
                continue;
            }
            let entry = match &server.transport {
                McpTransport::Stdio {
                    command,
                    args,
                    env_keys,
                } => {
                    let mut obj = Map::new();
                    obj.insert("command".into(), json!(command));
                    if !args.is_empty() {
                        obj.insert("args".into(), json!(args));
                    }
                    if !env_keys.is_empty() {
                        let mut env = Map::new();
                        for key in env_keys {
                            env.insert(key.clone(), json!(format!("${{{key}}}")));
                        }
                        obj.insert("env".into(), Value::Object(env));
                    }
                    Value::Object(obj)
                }
                McpTransport::Http { url, .. } => {
                    json!({ "type": "http", "url": url })
                }
            };
            map.insert(name.clone(), entry);
        }
        json!({ "mcpServers": Value::Object(map) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_config_roundtrip_and_standard_export() {
        let mut cfg = McpConfig::default();
        cfg.servers.insert(
            "filesystem".into(),
            McpServerConfig {
                enabled: true,
                description: Some("Local FS".into()),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec![
                        "-y".into(),
                        "@modelcontextprotocol/server-filesystem".into(),
                    ],
                    env_keys: vec!["MCP_ROOT".into()],
                },
            },
        );
        cfg.servers.insert(
            "disabled-http".into(),
            McpServerConfig {
                enabled: false,
                description: None,
                transport: McpTransport::Http {
                    url: "https://example.com/mcp".into(),
                    header_env_keys: vec![],
                },
            },
        );
        let dir = std::env::temp_dir().join(format!("vynx-mcp-test-{}", crate::new_run_id()));
        let path = project_mcp_path(&dir);
        save_mcp_file(&path, &cfg).unwrap();
        let loaded = load_mcp_file(&path).unwrap();
        assert_eq!(loaded, cfg);

        let exported = loaded.export_standard_json();
        assert!(exported["mcpServers"]["filesystem"].is_object());
        assert!(exported["mcpServers"].get("disabled-http").is_none());
        assert_eq!(
            exported["mcpServers"]["filesystem"]["env"]["MCP_ROOT"],
            "${MCP_ROOT}"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
