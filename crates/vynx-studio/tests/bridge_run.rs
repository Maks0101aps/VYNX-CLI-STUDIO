//! End-to-end headless test: `StudioBridge` ↔ `Controller` ↔ `fake_agent`.
//! No Slint window is created — the view model lives on the test thread.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use vynx_app::{AppEvent, ControllerContext};
use vynx_core::config::ProviderConfig;
use vynx_core::trust::TrustState;
use vynx_core::{AccessMode, ProviderId, RunStatus, RunStore};
use vynx_studio::bridge::StudioBridge;
use vynx_studio::state::StudioViewState;

fn fake_agent_bin(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vynx-studio-fake-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(if cfg!(windows) {
        "fake_agent.exe"
    } else {
        "fake_agent"
    });
    let source: &Path = &Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("fake_agent.rs");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let out = std::process::Command::new(rustc)
        .args(["--edition", "2024", "-o"])
        .arg(&exe)
        .arg(source)
        .output()
        .expect("run rustc for fake_agent");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    exe
}

#[test]
fn studio_bridge_runs_prompt_and_updates_view_state() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("vynx-studio-it-{}-{stamp}", std::process::id()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();

    let mut configs = BTreeMap::new();
    configs.insert(
        ProviderId::Codex,
        ProviderConfig {
            binary: Some(fake_agent_bin("prompt").to_string_lossy().into_owned()),
            ..Default::default()
        },
    );

    let state = StudioViewState::from_bundle(
        project.clone(),
        root.join("trust.json"),
        None,
        (
            vynx_core::config::ProjectConfig::default(),
            configs.clone(),
            None,
            TrustState::NotRequired,
        ),
    );
    let shared = Arc::new(Mutex::new(state));

    let (done_tx, done_rx) = mpsc::channel();
    let for_cb = Arc::clone(&shared);
    let mut bridge = StudioBridge::spawn(
        ControllerContext::new(RunStore::new(root.join("history")), root.join("trust.json")),
        move |event: AppEvent| {
            let is_done = matches!(event, AppEvent::RunCompleted { .. });
            if let Ok(mut st) = for_cb.lock() {
                st.apply_event(&event);
            }
            if is_done {
                let _ = done_tx.send(());
            }
        },
    )
    .expect("spawn StudioBridge");

    let command = shared
        .lock()
        .unwrap()
        .begin_prompt("End-to-end Studio check")
        .expect("prepare run");
    assert!(bridge.send(command));

    done_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("run should complete within 30s");

    {
        let st = shared.lock().unwrap();
        assert!(!st.busy, "busy should reset after RunCompleted");
        assert!(st.active_run_id.is_none());
        assert!(
            st.answer_text.contains("FAKE codex response"),
            "expected fake_agent response, got: {}",
            st.answer_text
        );
        assert!(st.answer_text.contains("End-to-end Studio check"));
        assert!(
            st.status_text.contains("succeeded"),
            "status: {}",
            st.status_text
        );
    }

    // History is the source of truth: RunRecord is persisted to disk.
    let history = vynx_app::ops::list_history(
        &RunStore::new(root.join("history")),
        Some(project.as_path()),
        10,
    )
    .expect("read history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, RunStatus::Succeeded);

    bridge.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn studio_bridge_runs_team_and_domain_ops() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("vynx-studio-ops-{}-{stamp}", std::process::id()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();

    let fake = fake_agent_bin("ops").to_string_lossy().into_owned();
    let mut configs = BTreeMap::new();
    for provider in [
        ProviderId::Codex,
        ProviderId::Antigravity,
        ProviderId::Opencode,
    ] {
        configs.insert(
            provider,
            ProviderConfig {
                binary: Some(fake.clone()),
                ..Default::default()
            },
        );
    }

    let state = StudioViewState::from_bundle(
        project.clone(),
        root.join("trust.json"),
        None,
        (
            vynx_core::config::ProjectConfig::default(),
            configs.clone(),
            None,
            TrustState::NotRequired,
        ),
    );
    let shared = Arc::new(Mutex::new(state));

    let (done_tx, done_rx) = mpsc::channel();
    let for_cb = Arc::clone(&shared);
    let mut bridge = StudioBridge::spawn(
        ControllerContext::new(RunStore::new(root.join("history")), root.join("trust.json")),
        move |event: AppEvent| {
            let kind = match &event {
                AppEvent::RunCompleted { .. } => "run_completed",
                AppEvent::HistoryLoaded { .. } => "history",
                AppEvent::ConfigSaved { .. } => "config",
                AppEvent::TrustUpdated { .. } => "trust",
                _ => "other",
            };
            if let Ok(mut st) = for_cb.lock() {
                st.apply_event(&event);
            }
            let _ = done_tx.send(kind.to_string());
        },
    )
    .expect("spawn StudioBridge");

    // Sequential chain of three roles with three different providers.
    let cmd = shared
        .lock()
        .unwrap()
        .begin_team("Studio role chain")
        .expect("prepare team run");
    assert!(bridge.send(cmd));
    let wait_for = |want: &str, timeout: Duration| {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                panic!("timed out waiting for event {want}");
            }
            match done_rx.recv_timeout(left) {
                Ok(kind) if kind == want => break,
                Ok(_) => continue,
                Err(_) => panic!("timed out waiting for event {want}"),
            }
        }
    };
    wait_for("run_completed", Duration::from_secs(40));

    {
        let st = shared.lock().unwrap();
        assert!(!st.busy);
        assert!(st.active_run_id.is_none());
        assert_eq!(st.team_steps.len(), 3);
        assert!(
            st.team_steps.iter().all(|s| s.status == "succeeded"),
            "{:?}",
            st.team_steps
        );
        assert!(st.team_log_text().contains("FAKE codex response"));
        assert!(st.team_log_text().contains("FAKE antigravity response"));
        assert!(st.team_log_text().contains("FAKE opencode response"));
    }

    // History and token usage are populated from real RunRecord entries.
    let cmd = shared.lock().unwrap().load_history();
    assert!(bridge.send(cmd));
    wait_for("history", Duration::from_secs(10));
    {
        let st = shared.lock().unwrap();
        assert_eq!(st.history.len(), 1);
        assert_eq!(st.history[0].status, RunStatus::Succeeded);
        assert_eq!(st.history[0].steps.len(), 3);
        assert_eq!(st.usage_rows.len(), 3);
    }

    // Saving settings, granting trust, and revoking trust go through the same bridge.
    let cmd = shared.lock().unwrap().save_settings(
        ["codex-mini".to_string(), String::new(), String::new()],
        AccessMode::WorkspaceWrite,
    );
    assert!(bridge.send(cmd));
    wait_for("config", Duration::from_secs(10));
    assert!(!shared.lock().unwrap().dirty_config);
    // Elevating access to workspace-write requires trust confirmation before running.
    assert!(shared.lock().unwrap().trust_badge().can_grant);

    let cmd = shared.lock().unwrap().grant_trust();
    assert!(bridge.send(cmd));
    wait_for("trust", Duration::from_secs(10));
    assert!(shared.lock().unwrap().trust_badge().can_revoke);
    assert!(!shared.lock().unwrap().trust_badge().can_grant);

    let cmd = shared.lock().unwrap().revoke_trust();
    assert!(bridge.send(cmd));
    wait_for("trust", Duration::from_secs(10));
    assert!(shared.lock().unwrap().trust_badge().can_grant);

    bridge.stop();
    let _ = std::fs::remove_dir_all(&root);
}
