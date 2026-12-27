//! GitHub Releases update checker and downloader for VYNX CLI & Studio.
//!
//! Uses native OS tools (`powershell` on Windows, `curl`/`wget` on Unix) so
//! VYNX needs zero extra HTTP/TLS crates and keeps binary sizes minimal.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

pub const DEFAULT_GITHUB_REPO: &str = "Maks0101aps/VYNX-CLI-STUDIO";
const CHECK_TIMEOUT: Duration = Duration::from_secs(12);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

/// Metadata about an available VYNX release on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag: String,
    pub release_url: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub published_at: Option<String>,
    pub notes_summary: String,
}

fn repo_slug() -> String {
    std::env::var("VYNX_UPDATE_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_REPO.to_string())
}

pub fn update_check_disabled() -> bool {
    std::env::var("VYNX_NO_UPDATE_CHECK")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false)
}

/// Compare two dotted numeric version strings (e.g. `0.5.3` vs `0.5.3.1` vs `0.6.0`).
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches('v')
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .filter_map(|part| part.parse::<u64>().ok())
            .collect()
    };
    let cur = parse(current);
    let lat = parse(latest);
    if cur.is_empty() || lat.is_empty() {
        return false;
    }
    let len = cur.len().max(lat.len());
    for i in 0..len {
        let a = *cur.get(i).unwrap_or(&0);
        let b = *lat.get(i).unwrap_or(&0);
        if b != a {
            return b > a;
        }
    }
    false
}

fn platform_asset_needle() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows-msvc"
    } else if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "linux-gnu"
    }
}

/// Parse GitHub's `/releases/latest` JSON payload into `Option<UpdateInfo>`.
/// Returns `Ok(None)` if the latest release is not newer than `current_version`.
pub fn parse_release_json(current_version: &str, raw: &str) -> Result<Option<UpdateInfo>, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid GitHub release JSON: {e}"))?;
    let tag = value
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub release response is missing tag_name".to_string())?
        .to_string();
    let latest_version = tag.trim_start_matches('v').to_string();
    if !is_newer_version(current_version, &latest_version) {
        return Ok(None);
    }
    let release_url = value
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("https://github.com/Maks0101aps/VYNX-CLI-STUDIO/releases")
        .to_string();
    let published_at = value
        .get("published_at")
        .and_then(Value::as_str)
        .map(str::to_string);
    let notes_summary = value
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(220)
        .collect();

    let needle = platform_asset_needle();
    let mut asset_name = None;
    let mut asset_url = None;
    if let Some(assets) = value.get("assets").and_then(Value::as_array) {
        // Prefer installer (.exe) on Windows if present, otherwise matching archive.
        let best = assets
            .iter()
            .find(|a| {
                a.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| cfg!(windows) && n.ends_with(".exe") && n.contains("setup"))
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    a.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| n.contains(needle))
                })
            });
        if let Some(asset) = best {
            asset_name = asset
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string);
            asset_url = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
    }

    Ok(Some(UpdateInfo {
        current_version: current_version.to_string(),
        latest_version,
        tag,
        release_url,
        asset_name,
        asset_url,
        published_at,
        notes_summary,
    }))
}

async fn fetch_url_text(url: &str) -> Result<String, String> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "$ErrorActionPreference='Stop'; \
             [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             $ProgressPreference='SilentlyContinue'; \
             (Invoke-WebRequest -UseBasicParsing -Headers @{'User-Agent'='vynx-updater';'Accept'='application/vnd.github+json'} -Uri $env:VYNX_URL).Content",
        ])
        .env("VYNX_URL", url);
        c
    } else if which::which("curl").is_ok() {
        let mut c = Command::new("curl");
        c.args([
            "-fsSL",
            "-H",
            "User-Agent: vynx-updater",
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ]);
        c
    } else {
        return Err("curl is required to check for updates".into());
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(CHECK_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "Update check timed out".to_string())?
        .map_err(|e| format!("Failed to run update check: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("GitHub release check failed: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn download_file(url: &str, dest: &Path) -> Result<(), String> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "$ErrorActionPreference='Stop'; \
             [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             $ProgressPreference='SilentlyContinue'; \
             Invoke-WebRequest -UseBasicParsing -Headers @{'User-Agent'='vynx-updater'} -Uri $env:VYNX_URL -OutFile $env:VYNX_DEST",
        ])
        .env("VYNX_URL", url)
        .env("VYNX_DEST", dest);
        c
    } else if which::which("curl").is_ok() {
        let mut c = Command::new("curl");
        c.args(["-fsSL", "-H", "User-Agent: vynx-updater", "-o"])
            .arg(dest)
            .arg(url);
        c
    } else {
        return Err("curl is required to download updates".into());
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(DOWNLOAD_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "Update download timed out".to_string())?
        .map_err(|e| format!("Failed to start update download: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Download failed: {}", err.trim()));
    }
    Ok(())
}

/// Query GitHub Releases for a newer version of VYNX.
pub async fn check_latest_release() -> Result<Option<UpdateInfo>, String> {
    if update_check_disabled() {
        return Ok(None);
    }
    let url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        repo_slug()
    );
    let body = fetch_url_text(&url).await?;
    parse_release_json(vynx_core::VYNX_VERSION, &body)
}

/// Download the platform release asset into `$VYNX_HOME/updates/<tag>/<asset>`.
pub async fn download_release(info: &UpdateInfo) -> Result<PathBuf, String> {
    let url = info
        .asset_url
        .as_deref()
        .ok_or_else(|| format!("No downloadable asset found; open {}", info.release_url))?;
    let filename = info.asset_name.as_deref().unwrap_or("vynx-update.archive");
    let safe_name = Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("vynx-update.archive");
    let dir = vynx_core::state_home().join("updates").join(&info.tag);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(safe_name);
    download_file(url, &dest).await?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_three_and_four_part_versions() {
        assert!(is_newer_version("0.5.2", "0.5.3"));
        assert!(is_newer_version("0.5.3", "0.5.3.1"));
        assert!(is_newer_version("0.5.3.1", "0.5.4"));
        assert!(is_newer_version("0.5.3", "v0.6.0"));
        assert!(!is_newer_version("0.5.3", "0.5.3"));
        assert!(!is_newer_version("0.5.3.2", "0.5.3.1"));
    }

    #[test]
    fn parses_github_release_payload_and_selects_platform_asset() {
        let json = r###"{
            "tag_name": "v0.6.0",
            "html_url": "https://github.com/Maks0101aps/VYNX-CLI-STUDIO/releases/tag/v0.6.0",
            "published_at": "2026-12-28T10:00:00Z",
            "body": "## Highlights\n- MCP support\n- Auto-update",
            "assets": [
                {"name": "vynx-v0.6.0-x86_64-pc-windows-msvc.zip", "browser_download_url": "https://example.com/win.zip"},
                {"name": "vynx-v0.6.0-x86_64-unknown-linux-gnu.tar.gz", "browser_download_url": "https://example.com/linux.tar.gz"},
                {"name": "vynx-v0.6.0-aarch64-apple-darwin.tar.gz", "browser_download_url": "https://example.com/mac.tar.gz"}
            ]
        }"###;
        let info = parse_release_json("0.5.3", json).unwrap().unwrap();
        assert_eq!(info.latest_version, "0.6.0");
        assert!(info.asset_name.is_some());
        assert!(info.asset_url.is_some());
        assert!(parse_release_json("0.6.0", json).unwrap().is_none());
    }
}
