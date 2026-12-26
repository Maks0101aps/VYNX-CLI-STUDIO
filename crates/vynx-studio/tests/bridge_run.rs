//! Сквозной headless-тест шага 2: `StudioBridge` ↔ `Controller` ↔ `fake_agent`.
//! Окно Slint не создаётся — модель представления живёт в потоке теста.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use vynx_app::{AppEvent, ControllerContext};
use vynx_core::config::ProviderConfig;
use vynx_core::trust::TrustState;
use vynx_core::{ProviderId, RunStatus, RunStore};
use vynx_studio::bridge::StudioBridge;
use vynx_studio::state::StudioViewState;

fn fake_agent_bin() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vynx-studio-fake-{}", std::process::id()));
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
        .expect("запуск rustc для fake_agent");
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
            binary: Some(fake_agent_bin().to_string_lossy().into_owned()),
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
    .expect("запуск StudioBridge");

    let spec = shared
        .lock()
        .unwrap()
        .begin_prompt("Сквозная проверка Studio")
        .expect("подготовка запуска");
    assert!(bridge.send(vynx_app::Command::StartRun(spec)));

    done_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("запуск должен завершиться за 30 с");

    {
        let st = shared.lock().unwrap();
        assert!(!st.busy, "busy должен сброситься после RunCompleted");
        assert!(st.active_run_id.is_none());
        assert!(
            st.answer_text.contains("FAKE codex ответ"),
            "ожидали ответ fake_agent, получили: {}",
            st.answer_text
        );
        assert!(st.answer_text.contains("Сквозная проверка Studio"));
        assert!(
            st.status_text.contains("успешно"),
            "статус: {}",
            st.status_text
        );
    }

    // История — источник правды: RunRecord сохранён на диск.
    let history = vynx_app::ops::list_history(
        &RunStore::new(root.join("history")),
        Some(project.as_path()),
        10,
    )
    .expect("чтение истории");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, RunStatus::Succeeded);

    bridge.stop();
    let _ = std::fs::remove_dir_all(&root);
}
