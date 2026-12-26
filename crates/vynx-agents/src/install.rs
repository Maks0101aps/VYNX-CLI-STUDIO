//! Official npm distributions, isolated from both the project and the system prefix.
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use vynx_core::ProviderId;

use crate::process::probe_version;
use crate::process_tree::ProcessTree;
use crate::{VersionCompatibility, adapter_for};

pub fn package(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Codex => "@openai/codex",
        ProviderId::Gemini => "@google/gemini-cli",
        ProviderId::Opencode => "@opencode/cli",
    }
}

fn root(provider: ProviderId) -> PathBuf {
    vynx_core::state_home().join("cli").join(provider.as_str())
}

// npm's Windows .cmd launchers pass arguments through cmd.exe. Resolve the
// actual JS or native entry instead, so prompts always remain separate arguments.
fn entry(prefix: &Path, provider: ProviderId) -> Option<PathBuf> {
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
    let relative = Path::new(bin.as_str().or_else(|| bin[provider.as_str()].as_str())?);
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let path = dir.join(relative);
    path.is_file().then_some(path)
}

pub fn managed_binary(provider: ProviderId) -> Option<PathBuf> {
    let base = root(provider);
    if !base.is_absolute() {
        return None;
    }
    entry(&base.join("current"), provider)
}

pub fn login_command(provider: ProviderId) -> Option<String> {
    let prefix = root(provider).join("current");
    let launcher = if cfg!(windows) {
        prefix.join(format!("{provider}.cmd"))
    } else {
        prefix.join("bin").join(provider.as_str())
    };
    if !launcher.is_file() {
        return None;
    }
    let args = match provider {
        ProviderId::Codex => " login",
        ProviderId::Gemini => "",
        ProviderId::Opencode => " auth login",
    };
    let path = launcher.to_string_lossy();
    Some(if cfg!(windows) {
        format!("& '{}'{}", path.replace('\'', "''"), args)
    } else {
        format!("'{}'{}", path.replace('\'', "'\\''"), args)
    })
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

const NODE_HELP: &str = "Установите Node.js LTS с npm с nodejs.org и перезапустите Studio.";
const REGISTRY: &str = "https://registry.npmjs.org/";

fn npm_command(provider: ProviderId, prefix: &Path) -> Result<Command, String> {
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
    let scope = name.split('/').next().unwrap();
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
        .arg(format!("--registry={REGISTRY}"))
        .arg(format!("--{scope}:registry={REGISTRY}"))
        .arg(format!("{name}@latest"))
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
        return "Нет связи с registry.npmjs.org. Проверьте подключение и повторите.".into();
    }
    let detail = stderr
        .lines()
        .filter(|s| !s.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "Ошибка npm. {}",
        detail.chars().take(300).collect::<String>()
    )
}

async fn download(provider: ProviderId, prefix: &Path) -> Result<String, String> {
    let mut cmd = npm_command(provider, prefix)?;
    let log = prefix.join("npm-stderr.log");
    cmd.stderr(fs::File::create(&log).map_err(|e| e.to_string())?);
    let mut tree = ProcessTree::prepare();
    tree.configure(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Не удалось запустить npm. {e}"))?;
    tree.attach(&child);
    let status = match tokio::time::timeout(Duration::from_secs(300), child.wait()).await {
        Ok(result) => result.map_err(|e| e.to_string())?,
        Err(_) => {
            tree.kill(&mut child);
            let _ = child.wait().await;
            return Err("Загрузка заняла больше 5 минут. Повторите попытку.".into());
        }
    };
    drop(cmd);
    if !status.success() {
        return Err(npm_error(&fs::read_to_string(log).unwrap_or_default()));
    }
    let _ = fs::remove_file(log);
    let binary = entry(prefix, provider).ok_or_else(|| {
        format!(
            "Пакет {} не содержит команды {provider}.",
            package(provider)
        )
    })?;
    let version = probe_version(&binary).await?;
    if !matches!(
        adapter_for(provider).check_version(&version),
        VersionCompatibility::Supported { .. }
    ) {
        return Err(format!(
            "Не удалось подтвердить совместимость версии {version}."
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
            "Папка current занята сторонними файлами",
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
        return Err("Укажите абсолютный путь VYNX_HOME.".into());
    }
    fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let staging = base.join(format!("new-{}", vynx_core::new_run_id()));
    fs::create_dir(&staging).map_err(|e| e.to_string())?;
    let staging = StagingDir(staging);
    let version = download(provider, &staging.0).await?;
    activate(&base, &staging.0).map_err(|e| format!("Не удалось включить новую версию. {e}"))?;
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_packages_only() {
        assert_eq!(package(ProviderId::Codex), "@openai/codex");
        assert_eq!(package(ProviderId::Gemini), "@google/gemini-cli");
        assert_eq!(package(ProviderId::Opencode), "@opencode/cli");
        assert!(npm_error("ENOTFOUND").contains("registry.npmjs.org"));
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
            .join("@google/gemini-cli");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("run.js"), b"").unwrap();
        fs::write(dir.join("../outside.js"), b"").unwrap();
        let manifest = dir.join("package.json");
        fs::write(&manifest, r#"{"name":"other","bin":"run.js"}"#).unwrap();
        assert!(entry(&base, ProviderId::Gemini).is_none());
        fs::write(
            &manifest,
            r#"{"name":"@google/gemini-cli","bin":"../outside.js"}"#,
        )
        .unwrap();
        assert!(entry(&base, ProviderId::Gemini).is_none());
        fs::write(
            &manifest,
            r#"{"name":"@google/gemini-cli","bin":{"gemini":"run.js"}}"#,
        )
        .unwrap();
        assert_eq!(entry(&base, ProviderId::Gemini), Some(dir.join("run.js")));
        fs::remove_dir_all(base).unwrap();
    }
}
