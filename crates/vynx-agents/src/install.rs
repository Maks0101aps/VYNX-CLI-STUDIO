//! Official CLI distributions, isolated from both the project and the system prefix.
//!
//! Codex and OpenCode are distributed via npm and installed into an isolated prefix.
//! Antigravity CLI (`agy`) is downloaded with the official installer from
//! antigravity.google into VYNX's staging directory; after verifying the version,
//! the binary is atomically switched into `current`.
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use vynx_core::ProviderId;

use crate::process::probe_version;
use crate::process_tree::ProcessTree;
use crate::{VersionCompatibility, adapter_for};

#[cfg(windows)]
const ANTIGRAVITY_INSTALL_PS1: &str = "https://antigravity.google/cli/install.ps1";
#[cfg(not(windows))]
const ANTIGRAVITY_INSTALL_SH: &str = "https://antigravity.google/cli/install.sh";
const ANTIGRAVITY_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const ANTIGRAVITY_INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

pub fn package(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Codex => "@openai/codex",
        ProviderId::Antigravity => "antigravity.google/cli",
        ProviderId::Opencode => "@opencode/cli",
        ProviderId::Claude => "@anthropic-ai/claude-code",
        ProviderId::Workbuddy => "@tencent-ai/codebuddy-code",
        ProviderId::Zcode => "zcode-app-cli",
        ProviderId::Kimi => "@moonshot-ai/kimi-code",
        ProviderId::Qwen => "@qwen-code/qwen-code",
        ProviderId::Copilot => "@github/copilot",
        ProviderId::Aider => "aider-chat",
        ProviderId::Cline => "cline",
        ProviderId::Goose => "block/goose",
        ProviderId::Vibe => "mistral-vibe",
        ProviderId::Roo => "@quantum-ai/roo-code-cli",
        ProviderId::Kilo => "@kilocode/cli",
    }
}

fn root(provider: ProviderId) -> PathBuf {
    vynx_core::state_home().join("cli").join(provider.as_str())
}

fn antigravity_binary(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) { "agy.exe" } else { "agy" })
}

// npm's Windows .cmd launchers pass arguments through cmd.exe. Resolve the
// actual JS or native entry instead, so prompts always remain separate arguments.
fn entry(prefix: &Path, provider: ProviderId) -> Option<PathBuf> {
    if provider == ProviderId::Antigravity {
        return None;
    }
    let modules = if cfg!(windows) {
        "node_modules"
    } else {
        "lib/node_modules"
    };
    let dir = prefix.join(modules).join(package(provider));
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("package.json")).ok()?).ok()?;
    if manifest["name"].as_str()? != package(provider) {
        return None;
    }
    let bin = &manifest["bin"];
    let relative = Path::new(
        bin.as_str()
            .or_else(|| bin[provider.default_program()].as_str())
            .or_else(|| bin[provider.as_str()].as_str())?,
    );
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let path = dir.join(relative);
    path.is_file().then_some(path)
}

fn managed_binary_in(base: &Path, provider: ProviderId) -> Option<PathBuf> {
    if !base.is_absolute() {
        return None;
    }
    if provider == ProviderId::Antigravity {
        let binary = antigravity_binary(&base.join("current"));
        return binary.is_file().then_some(binary);
    }
    entry(&base.join("current"), provider)
}

pub fn managed_binary(provider: ProviderId) -> Option<PathBuf> {
    managed_binary_in(&root(provider), provider)
}

fn shell_command(launcher: &Path, args: &str) -> String {
    let path = launcher.to_string_lossy();
    if cfg!(windows) {
        format!("& '{}'{}", path.replace('\'', "''"), args)
    } else {
        format!("'{}'{}", path.replace('\'', "'\\''"), args)
    }
}

fn login_command_in(base: &Path, provider: ProviderId) -> Option<String> {
    let prefix = base.join("current");
    if provider == ProviderId::Antigravity {
        let binary = antigravity_binary(&prefix);
        if !binary.is_file() {
            return None;
        }
        return Some(shell_command(&binary, " login"));
    }
    let program = provider.default_program();
    let launcher = if cfg!(windows) {
        prefix.join(format!("{program}.cmd"))
    } else {
        prefix.join("bin").join(program)
    };
    if !launcher.is_file() {
        return None;
    }
    let args = match provider {
        ProviderId::Codex => " login",
        ProviderId::Opencode => " auth login",
        ProviderId::Claude => " login",
        ProviderId::Workbuddy => " login",
        ProviderId::Zcode => "",
        ProviderId::Kimi => " login",
        ProviderId::Qwen => "",
        ProviderId::Copilot => " login",
        ProviderId::Aider => "",
        ProviderId::Cline => " auth",
        ProviderId::Goose => " configure",
        ProviderId::Vibe => "",
        ProviderId::Roo => "",
        ProviderId::Kilo => " auth",
        ProviderId::Antigravity => unreachable!("antigravity handled above"),
    };
    Some(shell_command(&launcher, args))
}

pub fn login_command(provider: ProviderId) -> Option<String> {
    login_command_in(&root(provider), provider)
}

pub(crate) fn agent_command(binary: &Path) -> Command {
    if matches!(
        binary.extension().and_then(|s| s.to_str()),
        Some("js" | "cjs" | "mjs")
    ) {
        let mut cmd = Command::new(which::which("node").unwrap_or_else(|_| "node".into()));
        cmd.arg(binary);
        cmd
    } else {
        Command::new(binary)
    }
}

const NODE_HELP: &str = "Install Node.js LTS with npm from nodejs.org and restart Studio.";
const REGISTRY: &str = "https://registry.npmjs.org/";

fn npm_command(provider: ProviderId, prefix: &Path) -> Result<Command, String> {
    if provider == ProviderId::Antigravity {
        return Err("Antigravity CLI is not installed via npm".into());
    }
    if provider == ProviderId::Aider {
        return Err(
            "Aider is installed via Python: run `pip install aider-install && aider-install` or `uv tool install aider-chat`."
                .into(),
        );
    }
    if provider == ProviderId::Goose {
        return Err(
            "Goose is distributed as a native binary: install from https://block.github.io/goose/docs/getting-started/installation."
                .into(),
        );
    }
    if provider == ProviderId::Vibe {
        return Err(
            "Mistral Vibe is installed via Python: run `uv tool install mistral-vibe` or `pip install mistral-vibe`."
                .into(),
        );
    }
    let node = which::which("node").map_err(|_| NODE_HELP.to_string())?;
    let npm = which::which(if cfg!(windows) { "npm.cmd" } else { "npm" })
        .map_err(|_| NODE_HELP.to_string())?;
    let script = npm
        .with_file_name("node_modules")
        .join("npm/bin/npm-cli.js");
    let mut cmd = if script.is_file() {
        let mut cmd = Command::new(node);
        cmd.arg(script);
        cmd
    } else {
        Command::new(npm)
    };

    let name = package(provider);
    cmd.current_dir(prefix)
        .args([
            "install",
            "--global",
            "--prefix=.",
            "--prefer-online",
            "--no-audit",
            "--no-fund",
            "--fetch-retries=1",
            "--include=optional",
            "--loglevel=error",
        ])
        .arg(format!("--registry={REGISTRY}"));
    if let Some(scope) = name.split('/').next().filter(|s| s.starts_with('@')) {
        cmd.arg(format!("--{scope}:registry={REGISTRY}"));
    }
    cmd.arg(format!("{name}@latest"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);
    Ok(cmd)
}

fn npm_error(stderr: &str) -> String {
    if stderr.contains("EBADENGINE") || stderr.contains("Unsupported engine") {
        return NODE_HELP.into();
    }
    if stderr.contains("EAI_AGAIN") || stderr.contains("ENOTFOUND") || stderr.contains("ETIMEDOUT")
    {
        return "Could not reach registry.npmjs.org. Check your connection and try again.".into();
    }
    let detail = stderr
        .lines()
        .filter(|s| !s.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "npm error. {}",
        detail.chars().take(300).collect::<String>()
    )
}

async fn run_helper(
    mut cmd: Command,
    log: &Path,
    timeout: Duration,
    timeout_message: &str,
    failure_prefix: &str,
) -> Result<(), String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(log).map_err(|e| e.to_string())?);
    let mut tree = ProcessTree::prepare();
    tree.configure(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{failure_prefix} Failed to spawn process. {e}"))?;
    tree.attach(&child);
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(result) => result.map_err(|e| e.to_string())?,
        Err(_) => {
            tree.kill(&mut child);
            let _ = child.wait().await;
            let _ = fs::remove_file(log);
            return Err(timeout_message.into());
        }
    };
    drop(cmd);
    if status.success() {
        let _ = fs::remove_file(log);
        return Ok(());
    }
    let stderr = fs::read_to_string(log).unwrap_or_default();
    let _ = fs::remove_file(log);
    let detail = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    if detail.is_empty() {
        Err(failure_prefix.trim_end_matches(['.', ' ']).to_string())
    } else {
        Err(format!(
            "{failure_prefix} {}",
            detail.chars().take(300).collect::<String>()
        ))
    }
}

#[cfg(windows)]
async fn download_antigravity_installer(prefix: &Path) -> Result<PathBuf, String> {
    let script = prefix.join("antigravity-install.ps1");
    let log = prefix.join("antigravity-download.log");
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        "$ErrorActionPreference='Stop'; \
         [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
         $ProgressPreference='SilentlyContinue'; \
         Invoke-WebRequest -UseBasicParsing -Uri $env:VYNX_ANTIGRAVITY_INSTALL_URL -OutFile $env:VYNX_ANTIGRAVITY_INSTALL_PATH",
    ])
    .env("VYNX_ANTIGRAVITY_INSTALL_URL", ANTIGRAVITY_INSTALL_PS1)
    .env("VYNX_ANTIGRAVITY_INSTALL_PATH", &script);
    run_helper(
        cmd,
        &log,
        ANTIGRAVITY_DOWNLOAD_TIMEOUT,
        "Downloading the Antigravity installer took longer than a minute. Please try again.",
        "Failed to download the official Antigravity installer.",
    )
    .await?;
    if !script.is_file() {
        return Err("The official Antigravity installer was not saved.".into());
    }
    Ok(script)
}

#[cfg(not(windows))]
async fn download_antigravity_installer(prefix: &Path) -> Result<PathBuf, String> {
    let script = prefix.join("antigravity-install.sh");
    let log = prefix.join("antigravity-download.log");
    let cmd = if which::which("curl").is_ok() {
        let mut cmd = Command::new("curl");
        cmd.args(["-fsSL", "-o"])
            .arg(&script)
            .arg(ANTIGRAVITY_INSTALL_SH);
        cmd
    } else if which::which("wget").is_ok() {
        let mut cmd = Command::new("wget");
        cmd.args(["-q", "-O"])
            .arg(&script)
            .arg(ANTIGRAVITY_INSTALL_SH);
        cmd
    } else {
        return Err("curl or wget is required to download the Antigravity installer.".into());
    };
    run_helper(
        cmd,
        &log,
        ANTIGRAVITY_DOWNLOAD_TIMEOUT,
        "Downloading the Antigravity installer took longer than a minute. Please try again.",
        "Failed to download the official Antigravity installer.",
    )
    .await?;
    if !script.is_file() {
        return Err("The official Antigravity installer was not saved.".into());
    }
    Ok(script)
}

/// Install Antigravity CLI using the official script into an isolated staging directory.
/// The script verifies the binary SHA-512 against the manifest and places `agy(.exe)`
/// directly into the specified `--dir`.
async fn download_antigravity(prefix: &Path) -> Result<String, String> {
    let script = download_antigravity_installer(prefix).await?;
    let log = prefix.join("antigravity-install.log");
    let cmd = if cfg!(windows) {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .arg("-d")
            .arg(prefix);
        cmd
    } else {
        let bash = which::which("bash")
            .map_err(|_| "bash is required to run the Antigravity installer.".to_string())?;
        let mut cmd = Command::new(bash);
        cmd.arg(&script).arg("-d").arg(prefix);
        cmd
    };
    let result = run_helper(
        cmd,
        &log,
        ANTIGRAVITY_INSTALL_TIMEOUT,
        "Installing Antigravity CLI took longer than 5 minutes. Please try again.",
        "The official Antigravity installer failed.",
    )
    .await;
    let _ = fs::remove_file(&script);
    result?;
    let binary = antigravity_binary(prefix);
    if !binary.is_file() {
        return Err("The Antigravity installer did not create the agy executable.".into());
    }
    let version = probe_version(&binary).await?;
    if !matches!(
        adapter_for(ProviderId::Antigravity).check_version(&version),
        VersionCompatibility::Supported { .. }
    ) {
        return Err(format!(
            "Could not confirm compatibility of version {version}."
        ));
    }
    Ok(version)
}

async fn download(provider: ProviderId, prefix: &Path) -> Result<String, String> {
    if provider == ProviderId::Antigravity {
        return download_antigravity(prefix).await;
    }
    let mut cmd = npm_command(provider, prefix)?;
    let log = prefix.join("npm-stderr.log");
    cmd.stderr(fs::File::create(&log).map_err(|e| e.to_string())?);
    let mut tree = ProcessTree::prepare();
    tree.configure(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start npm. {e}"))?;
    tree.attach(&child);
    let status = match tokio::time::timeout(Duration::from_secs(300), child.wait()).await {
        Ok(result) => result.map_err(|e| e.to_string())?,
        Err(_) => {
            tree.kill(&mut child);
            let _ = child.wait().await;
            return Err("Download took longer than 5 minutes. Please try again.".into());
        }
    };
    drop(cmd);
    if !status.success() {
        return Err(npm_error(&fs::read_to_string(log).unwrap_or_default()));
    }
    let _ = fs::remove_file(log);
    let binary = entry(prefix, provider).ok_or_else(|| {
        format!(
            "Package {} does not contain the {provider} command.",
            package(provider)
        )
    })?;
    let version = probe_version(&binary).await?;
    if !matches!(
        adapter_for(provider).check_version(&version),
        VersionCompatibility::Supported { .. }
    ) {
        return Err(format!(
            "Could not confirm compatibility of version {version}."
        ));
    }
    Ok(version)
}

fn activate(base: &Path, staging: &Path) -> std::io::Result<()> {
    let current = base.join("current");
    let previous = base.join(format!("old-{}", vynx_core::new_run_id()));
    let updating = current.exists();
    if updating && !current.join(".vynx-managed").is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "The current folder contains unmanaged files",
        ));
    }
    fs::write(staging.join(".vynx-managed"), b"1")?;
    if updating {
        fs::rename(&current, &previous)?;
    }
    if let Err(e) = fs::rename(staging, &current) {
        if updating {
            fs::rename(previous, current)?;
        }
        return Err(e);
    }
    if updating {
        let _ = fs::remove_dir_all(previous);
    }
    Ok(())
}

struct StagingDir(PathBuf);

impl Drop for StagingDir {
    fn drop(&mut self) {
        // The directory is gone after activation. Also clean up on task cancellation.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Install the official latest channel outside the project. Only activate a
/// new prefix after the installed executable has passed the version check.
pub async fn install_latest(provider: ProviderId) -> Result<String, String> {
    let base = root(provider);
    if !base.is_absolute() {
        return Err("Specify an absolute VYNX_HOME path.".into());
    }
    fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let staging = base.join(format!("new-{}", vynx_core::new_run_id()));
    fs::create_dir(&staging).map_err(|e| e.to_string())?;
    let staging = StagingDir(staging);
    let version = download(provider, &staging.0).await?;
    activate(&base, &staging.0).map_err(|e| format!("Failed to activate the new version. {e}"))?;
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_packages_only() {
        assert_eq!(package(ProviderId::Codex), "@openai/codex");
        assert_eq!(package(ProviderId::Antigravity), "antigravity.google/cli");
        assert_eq!(package(ProviderId::Opencode), "@opencode/cli");
        assert!(npm_error("ENOTFOUND").contains("registry.npmjs.org"));
        assert!(npm_command(ProviderId::Antigravity, Path::new(".")).is_err());
    }

    #[test]
    fn antigravity_uses_staged_binary_and_login_command() {
        let base = std::env::temp_dir().join(vynx_core::new_run_id());
        let current = base.join("current");
        fs::create_dir_all(&current).unwrap();
        let binary = antigravity_binary(&current);
        fs::write(&binary, b"").unwrap();
        if cfg!(windows) {
            assert!(
                login_command_in(&base, ProviderId::Antigravity)
                    .unwrap()
                    .contains("agy.exe' login")
            );
        } else {
            assert!(
                login_command_in(&base, ProviderId::Antigravity)
                    .unwrap()
                    .ends_with("/agy' login")
            );
        }
        assert_eq!(
            managed_binary_in(&base, ProviderId::Antigravity),
            Some(binary)
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn install_switches_only_verified_managed_folders() {
        let base = std::env::temp_dir().join(vynx_core::new_run_id());
        let current = base.join("current");
        let staging = base.join("new");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir(&current).unwrap();
        fs::write(current.join("keep"), b"old").unwrap();
        assert!(activate(&base, &staging).is_err());
        assert!(current.join("keep").is_file());
        fs::write(current.join(".vynx-managed"), b"1").unwrap();
        fs::write(staging.join("new-cli"), b"new").unwrap();
        activate(&base, &staging).unwrap();
        assert!(current.join("new-cli").is_file());
        assert!(!staging.exists());
        assert!(activate(&base, &staging).is_err());
        assert!(current.join("new-cli").is_file());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn manifest_must_match_the_provider_and_stay_inside_the_package() {
        let base = std::env::temp_dir().join(vynx_core::new_run_id());
        let dir = base
            .join(if cfg!(windows) {
                "node_modules"
            } else {
                "lib/node_modules"
            })
            .join("@opencode/cli");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("run.js"), b"").unwrap();
        fs::write(dir.join("../outside.js"), b"").unwrap();
        let manifest = dir.join("package.json");
        fs::write(&manifest, r#"{"name":"other","bin":"run.js"}"#).unwrap();
        assert!(entry(&base, ProviderId::Opencode).is_none());
        fs::write(
            &manifest,
            r#"{"name":"@opencode/cli","bin":"../outside.js"}"#,
        )
        .unwrap();
        assert!(entry(&base, ProviderId::Opencode).is_none());
        fs::write(
            &manifest,
            r#"{"name":"@opencode/cli","bin":{"opencode":"run.js"}}"#,
        )
        .unwrap();
        assert_eq!(entry(&base, ProviderId::Opencode), Some(dir.join("run.js")));
        assert!(entry(&base, ProviderId::Antigravity).is_none());
        fs::remove_dir_all(base).unwrap();
    }
}
