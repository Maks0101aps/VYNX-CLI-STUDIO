//! Remaining account quota via official CLIs.
//!
//! VYNX does not read or store OAuth tokens or auth files: the installed CLI
//! itself reports quota using the user's existing login.
//!
//! * Codex — JSON-RPC `codex app-server`: `initialize`, `initialized`,
//!   `account/read`, `account/rateLimits/read`. The official protocol returns
//!   `usedPercent` for the 5-hour and weekly windows, plan type, and credits.
//! * Antigravity — `agy usage --json` (since 1.5.22) or the equivalent
//!   `agy -p "/usage" --output-format json` for older versions.
//!   `remaining_fraction` is the REMAINING fraction, so VYNX converts it
//!   to `used_percent`.
//!
//! OpenCode does not expose account quota via its CLI.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use vynx_core::ProviderId;
use vynx_core::config::ProviderConfig;

use crate::antigravity::parse_json_document;
use crate::install::agent_command;
use crate::process::resolve_binary;

/// How long to wait for a CLI quota response.
pub const QUOTA_TIMEOUT: Duration = Duration::from_secs(30);

/// A single account rate-limit window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaWindow {
    /// Provider window identifier (e.g. `gemini-weekly` or `codex-primary`).
    pub id: String,
    /// Model or limit group: `Gemini`, `Claude & GPT`, `Codex`.
    pub group: String,
    /// Human-readable window label: `5 hours`, `Week`.
    pub label: String,
    /// Percentage of quota used, 0–100.
    pub used_percent: f64,
    /// Unix timestamp when the window resets, if known and not a placeholder.
    pub resets_at: Option<i64>,
}

impl QuotaWindow {
    /// Percentage of quota remaining, 0–100.
    pub fn remaining_percent(&self) -> f64 {
        (100.0 - self.used_percent).clamp(0.0, 100.0)
    }

    /// Relative reset countdown relative to `now` (Unix seconds), e.g. `"resets in 2h 15m"`.
    pub fn format_reset(&self, now: i64) -> Option<String> {
        let resets_at = self.resets_at?;
        let remaining = resets_at.checked_sub(now)?;
        if remaining <= 0 {
            return None;
        }
        let mins = remaining / 60;
        let label = if mins < 1 {
            "<1m".to_string()
        } else if mins < 60 {
            format!("{mins}m")
        } else if mins < 24 * 60 {
            let hours = mins / 60;
            let rem_mins = mins % 60;
            if rem_mins == 0 {
                format!("{hours}h")
            } else {
                format!("{hours}h {rem_mins}m")
            }
        } else {
            let days = mins / (24 * 60);
            let rem_hours = (mins % (24 * 60)) / 60;
            if rem_hours == 0 {
                format!("{days}d")
            } else {
                format!("{days}d {rem_hours}h")
            }
        };
        Some(format!("resets in {label}"))
    }

    /// Compact single-line summary including remaining percentage and optional reset countdown.
    pub fn format_summary(&self, now: i64) -> String {
        let base = format!(
            "{} · {}: {:.0}% left",
            self.group,
            self.label,
            self.remaining_percent()
        );
        match self.format_reset(now) {
            Some(reset) => format!("{base} ({reset})"),
            None => base,
        }
    }
}

/// Quota snapshot for a single provider.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaReport {
    pub provider: ProviderId,
    /// Account plan/tier (`ChatGPT Plus`, `Google AI Pro`, etc.).
    pub plan: Option<String>,
    /// Additional note (credits, login-type limitations).
    pub note: Option<String>,
    pub windows: Vec<QuotaWindow>,
    /// Unix timestamp when the snapshot was fetched.
    pub fetched_at: i64,
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Fetch remaining account quota through the provider's official CLI.
pub async fn fetch_quota(
    provider: ProviderId,
    config: &ProviderConfig,
) -> Result<QuotaReport, String> {
    match provider {
        ProviderId::Codex => {
            let binary = resolve_binary(provider, config).map_err(|e| e.to_string())?;
            fetch_codex(&binary).await
        }
        ProviderId::Antigravity => {
            let binary = resolve_binary(provider, config).map_err(|e| e.to_string())?;
            fetch_antigravity(&binary).await
        }
        ProviderId::Opencode => {
            Err("OpenCode does not expose account quota through its CLI".to_string())
        }
        ProviderId::Claude => {
            Err("Claude Code does not expose account quota through its CLI".to_string())
        }
        ProviderId::Workbuddy => {
            Err("WorkBuddy does not expose account quota through its CLI".to_string())
        }
        ProviderId::Zcode => {
            Err("ZCode (GLM) does not expose account quota through its CLI".to_string())
        }
        ProviderId::Kimi => {
            Err("Kimi Code does not expose account quota through its CLI".to_string())
        }
        ProviderId::Qwen => {
            Err("Qwen Code does not expose account quota through its CLI".to_string())
        }
        ProviderId::Copilot => {
            Err("GitHub Copilot does not expose account quota through its CLI".to_string())
        }
    }
}

// ── Codex app-server ────────────────────────────────────────────────────────

async fn send_json_line(
    stdin: &mut tokio::process::ChildStdin,
    value: &Value,
) -> Result<(), String> {
    let mut line = serde_json::to_string(value).map_err(|e| e.to_string())?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Codex app-server closed stdin: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("Codex app-server: write error: {e}"))
}

async fn read_response(
    reader: &mut BufReader<tokio::process::ChildStdout>,
    id: u64,
) -> Result<Value, String> {
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("Codex app-server: read error: {e}"))?;
        if read == 0 {
            return Err("Codex app-server exited without answering the request".to_string());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if value.get("id").and_then(Value::as_u64) != Some(id) {
            // Skip notifications and unrelated responses.
            continue;
        }
        if let Some(error) = value.get("error").filter(|e| !e.is_null()) {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or("unknown error");
            return Err(message.to_string());
        }
        return value
            .get("result")
            .cloned()
            .ok_or_else(|| "Codex app-server returned a response without result".to_string());
    }
}

fn codex_auth_hint(error: String) -> String {
    let lower = error.to_lowercase();
    if lower.contains("not logged in")
        || lower.contains("login")
        || lower.contains("unauthorized")
        || lower.contains("authentication")
        || lower.contains("401")
    {
        "Codex CLI is not authenticated — run `codex login` in your terminal and try again."
            .to_string()
    } else {
        format!("Codex app-server: {error}")
    }
}

async fn fetch_codex(binary: &Path) -> Result<QuotaReport, String> {
    let mut cmd = agent_command(binary);
    cmd.arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start Codex app-server: {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Codex app-server: stdin unavailable".to_string())?;
    let mut stdout = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| "Codex app-server: stdout unavailable".to_string())?,
    );

    let exchange = async {
        send_json_line(
            &mut stdin,
            &serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "clientInfo": {
                        "name": "vynx",
                        "title": "VYNX",
                        "version": vynx_core::VYNX_VERSION,
                    },
                    "capabilities": { "experimentalApi": true },
                },
            }),
        )
        .await?;
        read_response(&mut stdout, 1)
            .await
            .map_err(codex_auth_hint)?;

        send_json_line(
            &mut stdin,
            &serde_json::json!({ "jsonrpc": "2.0", "method": "initialized" }),
        )
        .await?;

        send_json_line(
            &mut stdin,
            &serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "account/read",
                "params": { "refreshToken": false },
            }),
        )
        .await?;
        let account = read_response(&mut stdout, 2)
            .await
            .map_err(codex_auth_hint)?;

        send_json_line(
            &mut stdin,
            &serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "account/rateLimits/read",
            }),
        )
        .await?;
        let limits = read_response(&mut stdout, 3)
            .await
            .map_err(codex_auth_hint)?;

        parse_codex_quota(&limits, Some(&account), now_unix())
    };

    let result = tokio::time::timeout(QUOTA_TIMEOUT, exchange).await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    match result {
        Ok(result) => result,
        Err(_) => Err(format!(
            "Codex app-server did not respond within {}s",
            QUOTA_TIMEOUT.as_secs()
        )),
    }
}

/// Parse `account/rateLimits/read` (and optionally `account/read`) response.
fn parse_codex_quota(
    response: &Value,
    account_response: Option<&Value>,
    now: i64,
) -> Result<QuotaReport, String> {
    let rate_limits = response
        .get("rateLimits")
        .filter(|value| value.is_object())
        .ok_or_else(|| {
            "Codex CLI did not return account rate-limit data (you may need to run `codex login`)"
                .to_string()
        })?;

    let mut notes: Vec<String> = Vec::new();
    let account = account_response
        .and_then(|value| value.get("account"))
        .filter(|value| !value.is_null());
    let account_type = account
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str);
    if account_type == Some("apiKey") {
        notes.push("Signed in with an API key: ChatGPT account quota is unavailable.".to_string());
    } else if account.is_none()
        && account_response
            .and_then(|value| value.get("requiresOpenaiAuth"))
            .and_then(Value::as_bool)
            == Some(true)
    {
        return Err(
            "Codex CLI is not authenticated — run `codex login` in your terminal and try again."
                .to_string(),
        );
    }

    let mut windows = Vec::new();
    let base_id = rate_limits.get("limitId").and_then(Value::as_str);
    append_codex_snapshot(&mut windows, rate_limits, base_id.unwrap_or("codex"));
    if let Some(map) = response
        .get("rateLimitsByLimitId")
        .and_then(Value::as_object)
    {
        for (key, snapshot) in map {
            if !snapshot.is_object() {
                continue;
            }
            if base_id == Some(key.as_str()) || snapshot == rate_limits {
                continue;
            }
            append_codex_snapshot(&mut windows, snapshot, key.as_str());
        }
    }

    if windows.is_empty() {
        return Err("Codex CLI did not return any account rate-limit windows".to_string());
    }

    let plan = rate_limits
        .get("planType")
        .and_then(Value::as_str)
        .or_else(|| {
            account
                .and_then(|value| value.get("planType"))
                .and_then(Value::as_str)
        })
        .and_then(plan_display);

    if let Some(credits) = rate_limits.get("credits") {
        let unlimited = credits
            .get("unlimited")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_credits = credits
            .get("hasCredits")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let balance = credits
            .get("balance")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if unlimited {
            notes.push("Unlimited extra credits.".to_string());
        } else if has_credits && let Some(balance) = balance {
            notes.push(format!("Extra credits: {balance}."));
        }
    }
    if rate_limits
        .get("spendControlReached")
        .and_then(Value::as_bool)
        == Some(true)
    {
        notes.push("Account spend limit reached.".to_string());
    }

    Ok(QuotaReport {
        provider: ProviderId::Codex,
        plan,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
        windows,
        fetched_at: now,
    })
}

fn append_codex_snapshot(windows: &mut Vec<QuotaWindow>, snapshot: &Value, limit_id: &str) {
    let group = snapshot
        .get("limitName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(if limit_id == "codex" {
            "Codex"
        } else {
            limit_id
        })
        .to_string();
    for key in ["primary", "secondary"] {
        let Some(window) = snapshot.get(key).filter(|value| value.is_object()) else {
            continue;
        };
        let Some(used) = window.get("usedPercent").and_then(Value::as_f64) else {
            continue;
        };
        let minutes = window
            .get("windowDurationMins")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok());
        let label = minutes.map(window_label_minutes).unwrap_or_else(|| {
            if key == "primary" {
                "Primary window"
            } else {
                "Secondary window"
            }
            .to_string()
        });
        windows.push(QuotaWindow {
            id: format!("{limit_id}-{key}"),
            group: group.clone(),
            label,
            used_percent: used.clamp(0.0, 100.0),
            resets_at: window
                .get("resetsAt")
                .and_then(Value::as_i64)
                .filter(|value| *value > 0),
        });
    }
}

fn window_label_minutes(minutes: u32) -> String {
    match minutes {
        300 => "5 hours".to_string(),
        10_080 => "Week".to_string(),
        1_440 => "Day".to_string(),
        60 => "1 hour".to_string(),
        value if value % 1_440 == 0 => format!("{}d", value / 1_440),
        value if value % 60 == 0 => format!("{}h", value / 60),
        value => format!("{value}m"),
    }
}

fn plan_display(plan: &str) -> Option<String> {
    let label = match plan.trim().to_ascii_lowercase().as_str() {
        "" | "unknown" => return None,
        "free" => "ChatGPT Free",
        "go" => "ChatGPT Go",
        "plus" => "ChatGPT Plus",
        "pro" => "ChatGPT Pro",
        "prolite" => "ChatGPT Pro Lite",
        "promax" => "ChatGPT Pro Max",
        "team" => "ChatGPT Team",
        "business" | "self_serve_business_prolite" | "self_serve_business_usage_based" => {
            "ChatGPT Business"
        }
        "enterprise"
        | "ent26"
        | "hc_consumption"
        | "law"
        | "finserv"
        | "enterprise_cbp_automation"
        | "enterprise_cbp_usage_based" => "ChatGPT Enterprise",
        "edu" | "edu_plus" | "edu_pro" => "ChatGPT Edu",
        "sci" | "sci_plus" => "ChatGPT Science",
        other => return Some(format!("ChatGPT ({other})")),
    };
    Some(label.to_string())
}

// ── Antigravity ─────────────────────────────────────────────────────────────

async fn run_antigravity_usage(binary: &Path, args: &[&str]) -> Result<String, String> {
    let future = agent_command(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let output = match tokio::time::timeout(QUOTA_TIMEOUT, future).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(format!("failed to start Antigravity CLI: {err}")),
        Err(_) => {
            return Err(format!(
                "Antigravity CLI did not respond within {}s",
                QUOTA_TIMEOUT.as_secs()
            ));
        }
    };
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = first_lines(if stderr.trim().is_empty() {
        &stdout
    } else {
        &stderr
    });
    let code = output
        .status
        .code()
        .map(|code| format!("exit {code}"))
        .unwrap_or_else(|| "signal".to_string());
    Err(if detail.is_empty() {
        format!("Antigravity CLI failed ({code})")
    } else {
        format!("Antigravity CLI ({code}): {detail}")
    })
}

fn first_lines(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(300)
        .collect()
}

async fn fetch_antigravity(binary: &Path) -> Result<QuotaReport, String> {
    let mut errors = Vec::new();

    match run_antigravity_usage(binary, &["usage", "--json"]).await {
        Ok(stdout) => match parse_antigravity_quota(&stdout, now_unix()) {
            Ok(report) => return Ok(report),
            Err(err) => errors.push(err),
        },
        Err(err) => errors.push(err),
    }

    // Fallback for versions prior to 1.5.22: same JSON printed by `/usage`.
    match run_antigravity_usage(binary, &["-p", "/usage", "--output-format", "json"]).await {
        Ok(stdout) => match parse_antigravity_quota(&stdout, now_unix()) {
            Ok(report) => return Ok(report),
            Err(err) => errors.push(err),
        },
        Err(err) => errors.push(err),
    }

    let combined = errors.join(" ").to_lowercase();
    if combined.contains("api key") || combined.contains("api_key") || combined.contains("api-key")
    {
        return Err(
            "Antigravity CLI is using an API key — account quota is unavailable. Sign in with `agy login`."
                .to_string(),
        );
    }
    if combined.contains("login")
        || combined.contains("logged in")
        || combined.contains("sign in")
        || combined.contains("unauthorized")
        || combined.contains("authenticate")
    {
        return Err(
            "Antigravity CLI is not authenticated — run `agy login` in your terminal and sign in with your Google account."
                .to_string(),
        );
    }
    let unique: Vec<&str> = errors
        .iter()
        .map(String::as_str)
        .filter(|err| !err.is_empty())
        .collect();
    Err(format!(
        "Failed to fetch Antigravity quota: {}",
        unique.join("; ")
    ))
}

/// Parse JSON output from `agy usage --json` or `agy -p "/usage" --output-format json`.
fn parse_antigravity_quota(stdout: &str, now: i64) -> Result<QuotaReport, String> {
    let Some(value) = parse_json_document(stdout) else {
        return Err("Antigravity CLI did not return JSON output.".to_string());
    };

    let status = value
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|status| !status.is_empty());
    if let Some(status) = status
        && !status.eq_ignore_ascii_case("SUCCESS")
    {
        let detail = value
            .get("error")
            .and_then(|err| {
                err.as_str().map(str::to_string).or_else(|| {
                    err.get("message")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
            })
            .or_else(|| {
                value
                    .get("response")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .map(|text| first_lines(&text))
            .filter(|text| !text.is_empty());
        return Err(match detail {
            Some(detail) => format!("Antigravity CLI: {detail} (status {status})"),
            None => format!("Antigravity CLI exited with status {status}"),
        });
    }

    let groups = value
        .pointer("/command/data/groups")
        .or_else(|| value.pointer("/data/groups"))
        .and_then(Value::as_array)
        .ok_or_else(|| "Antigravity CLI did not return quota groups.".to_string())?;

    let mut windows = Vec::new();
    let mut managed_notice = false;
    for group in groups {
        let group_name = group
            .get("name")
            .or_else(|| group.get("displayName"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let description = group
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if description
            .to_lowercase()
            .contains("contact your administrator for usage details")
        {
            managed_notice = true;
        }
        let buckets = group
            .get("buckets")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for (index, bucket) in buckets.iter().enumerate() {
            let Some(fraction) = bucket.get("remaining_fraction").and_then(Value::as_f64) else {
                // Missing fraction means "no data", not 0% remaining.
                continue;
            };
            if !fraction.is_finite() {
                continue;
            }
            let id = bucket
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("bucket-{}", index + 1));
            let raw_window = bucket
                .get("window")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let group_label = clean_antigravity_group(&group_name, &id);
            let label = antigravity_window_label(raw_window, bucket);
            let used_percent = ((1.0 - fraction.clamp(0.0, 1.0)) * 100.0).clamp(0.0, 100.0);
            let resets_at = bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(|text| DateTime::parse_from_rfc3339(text.trim()).ok())
                .map(|time| time.timestamp())
                .filter(|timestamp| *timestamp > 0);
            windows.push(QuotaWindow {
                id,
                group: group_label,
                label,
                used_percent,
                resets_at,
            });
        }
    }

    if windows.is_empty() {
        return Err(if managed_notice {
            "Google does not report remaining quota for this account — contact your administrator."
                .to_string()
        } else {
            "Antigravity CLI did not return remaining account quota data.".to_string()
        });
    }

    Ok(QuotaReport {
        provider: ProviderId::Antigravity,
        plan: None,
        note: None,
        windows,
        fetched_at: now,
    })
}

fn clean_antigravity_group(name: &str, bucket_id: &str) -> String {
    let trimmed = name.trim();
    if !trimmed.is_empty() {
        let base = trimmed
            .strip_suffix(" Models")
            .or_else(|| trimmed.strip_suffix(" models"))
            .unwrap_or(trimmed);
        if base.eq_ignore_ascii_case("Claude and GPT") {
            return "Claude & GPT".to_string();
        }
        if base.eq_ignore_ascii_case("gemini") {
            return "Gemini".to_string();
        }
        if !base.is_empty() {
            return base.to_string();
        }
    }
    let prefix = bucket_id.split('-').next().unwrap_or_default();
    match prefix {
        "gemini" => "Gemini".to_string(),
        "3p" => "Claude & GPT".to_string(),
        _ => "Antigravity".to_string(),
    }
}

fn antigravity_window_label(raw_window: &str, bucket: &Value) -> String {
    match raw_window.to_ascii_lowercase().as_str() {
        "weekly" | "week" | "7d" => return "Week".to_string(),
        "5h" | "five_hour" | "five-hour" | "five_hours" => return "5 hours".to_string(),
        "daily" | "day" | "1d" => return "Day".to_string(),
        "" => {}
        other => return other.to_string(),
    }
    bucket
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "Quota".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_codex_rate_limits_from_app_server() {
        let response = json!({
            "ordinaryUsageAllowed": true,
            "rateLimits": {
                "limitId": "codex",
                "limitName": null,
                "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1798307895 },
                "secondary": { "usedPercent": 16, "windowDurationMins": 10080, "resetsAt": 1798876578 },
                "credits": { "hasCredits": false, "unlimited": false, "balance": "0" },
                "spendControlReached": false,
                "planType": "plus"
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex",
                    "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1798307895 },
                    "secondary": { "usedPercent": 16, "windowDurationMins": 10080, "resetsAt": 1798876578 }
                }
            }
        });
        let account = json!({
            "account": { "type": "chatgpt", "email": "user@example.com", "planType": "plus" },
            "requiresOpenaiAuth": false
        });
        let report = parse_codex_quota(&response, Some(&account), 100).unwrap();
        assert_eq!(report.provider, ProviderId::Codex);
        assert_eq!(report.plan.as_deref(), Some("ChatGPT Plus"));
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].id, "codex-primary");
        assert_eq!(report.windows[0].group, "Codex");
        assert_eq!(report.windows[0].label, "5 hours");
        assert_eq!(report.windows[0].used_percent, 12.0);
        assert_eq!(report.windows[0].resets_at, Some(1798307895));
        assert_eq!(report.windows[0].remaining_percent(), 88.0);
        assert_eq!(report.windows[1].label, "Week");
        assert_eq!(report.windows[1].used_percent, 16.0);
        assert!(report.note.is_none());
        assert_eq!(report.fetched_at, 100);
    }

    #[test]
    fn codex_parses_extra_limits_credits_and_api_key_note() {
        let response = json!({
            "rateLimits": {
                "limitId": "codex",
                "primary": { "usedPercent": 5, "windowDurationMins": 300 },
                "secondary": null,
                "credits": { "hasCredits": true, "unlimited": false, "balance": "25" }
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex",
                    "primary": { "usedPercent": 5, "windowDurationMins": 300 }
                },
                "codex_other": {
                    "limitId": "codex_other",
                    "limitName": "Extra model",
                    "primary": { "usedPercent": 150, "windowDurationMins": 60 }
                }
            }
        });
        let account = json!({ "account": { "type": "apiKey" }, "requiresOpenaiAuth": false });
        let report = parse_codex_quota(&response, Some(&account), 0).unwrap();
        assert_eq!(report.plan, None);
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[1].group, "Extra model");
        assert_eq!(report.windows[1].label, "1 hour");
        assert_eq!(report.windows[1].used_percent, 100.0);
        let note = report.note.unwrap();
        assert!(note.contains("API key"), "{note}");
        assert!(note.contains("25"), "{note}");
    }

    #[test]
    fn codex_rejects_missing_limits_and_unauthorized_account() {
        let err = parse_codex_quota(&json!({}), None, 0).unwrap_err();
        assert!(
            err.contains("did not return account rate-limit data"),
            "{err}"
        );

        let err = parse_codex_quota(
            &json!({ "rateLimits": { "primary": { "usedPercent": 0 } } }),
            Some(&json!({ "account": null, "requiresOpenaiAuth": true })),
            0,
        )
        .unwrap_err();
        assert!(err.contains("codex login"), "{err}");
    }

    #[test]
    fn parses_antigravity_usage_json() {
        let stdout = r#"{
            "status": "SUCCESS",
            "response": "usage text",
            "usage": {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0},
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.74, "reset_time": "2026-12-14T22:52:15Z"},
                                {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0, "reset_time": "2026-12-08T03:52:15Z"}
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"},
                                {"id": "3p-5h", "window": "5h", "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"}
                            ]
                        }
                    ]
                }
            }
        }"#;
        let report = parse_antigravity_quota(stdout, 42).unwrap();
        assert_eq!(report.provider, ProviderId::Antigravity);
        assert_eq!(report.fetched_at, 42);
        assert_eq!(report.windows.len(), 4);
        assert_eq!(report.windows[0].group, "Gemini");
        assert_eq!(report.windows[0].label, "Week");
        assert!((report.windows[0].used_percent - 26.0).abs() < 1e-9);
        assert_eq!(report.windows[0].resets_at, Some(1797288735));
        assert_eq!(report.windows[1].used_percent, 100.0);
        assert_eq!(report.windows[2].group, "Claude & GPT");
        assert_eq!(report.windows[2].used_percent, 0.0);
        assert_eq!(report.windows[2].resets_at, None);
    }

    #[test]
    fn antigravity_skips_missing_fraction_and_tolerates_warning_lines() {
        let stdout = "Loaded cached credentials.\n{\"status\":\"SUCCESS\",\"command\":{\"data\":{\"groups\":[{\"name\":\"Gemini Models\",\"buckets\":[{\"id\":\"gemini-weekly\",\"window\":\"weekly\",\"remaining_fraction\":0.5},{\"id\":\"gemini-5h\",\"window\":\"5h\"}]}]}}}";
        let report = parse_antigravity_quota(stdout, 0).unwrap();
        assert_eq!(report.windows.len(), 1);
        assert_eq!(report.windows[0].id, "gemini-weekly");
        assert!((report.windows[0].used_percent - 50.0).abs() < 1e-9);
    }

    #[test]
    fn antigravity_group_falls_back_to_bucket_prefix() {
        let stdout = r#"{"status":"SUCCESS","command":{"data":{"groups":[
            {"buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":1}]},
            {"name":"Team Models","buckets":[{"id":"team-weekly","window":"weekly","remaining_fraction":0.25}]}
        ]}}}"#;
        let report = parse_antigravity_quota(stdout, 0).unwrap();
        assert_eq!(report.windows[0].group, "Claude & GPT");
        assert_eq!(report.windows[1].group, "Team");
    }

    #[test]
    fn antigravity_reports_errors_and_empty_quota() {
        let err = parse_antigravity_quota(
            r#"{"status":"ERROR","response":"quota unavailable","error":"boom","command":{"data":{"groups":[]}}}"#,
            0,
        )
        .unwrap_err();
        assert!(err.contains("boom") && err.contains("ERROR"), "{err}");

        let err = parse_antigravity_quota(
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","description":"Contact your administrator for usage details","buckets":[]}]}}}"#,
            0,
        )
        .unwrap_err();
        assert!(err.contains("administrator"), "{err}");

        let err = parse_antigravity_quota(
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"id":"gemini-5h"}]}]}}}"#,
            0,
        )
        .unwrap_err();
        assert!(err.contains("did not return"), "{err}");

        let err = parse_antigravity_quota("plain text", 0).unwrap_err();
        assert!(err.contains("JSON"), "{err}");
    }

    #[test]
    fn formats_reset_duration_for_days_hours_minutes_and_past() {
        let mut window = QuotaWindow {
            id: "codex-primary".into(),
            group: "Codex".into(),
            label: "5 hours".into(),
            used_percent: 25.0,
            resets_at: None,
        };
        assert_eq!(window.format_reset(1_000), None);
        assert_eq!(window.format_summary(1_000), "Codex · 5 hours: 75% left");

        window.resets_at = Some(900);
        assert_eq!(window.format_reset(1_000), None);

        window.resets_at = Some(1_030);
        assert_eq!(window.format_reset(1_000).as_deref(), Some("resets in <1m"));

        window.resets_at = Some(1_000 + 42 * 60);
        assert_eq!(window.format_reset(1_000).as_deref(), Some("resets in 42m"));

        window.resets_at = Some(1_000 + (2 * 60 + 15) * 60);
        assert_eq!(
            window.format_summary(1_000),
            "Codex · 5 hours: 75% left (resets in 2h 15m)"
        );

        window.resets_at = Some(1_000 + (3 * 24 + 4) * 3600);
        assert_eq!(
            window.format_reset(1_000).as_deref(),
            Some("resets in 3d 4h")
        );
    }
}
