//! Background run execution via `vynx-engine` and background CLI probing.
//!
//! UI-agnostic successor to `vynx-cli::tui::runner`: has no knowledge of
//! Ratatui or keybindings, and emits a stream of [`AppEvent`] instead.
use std::collections::BTreeMap;
use std::path::Path;

use tokio::sync::mpsc;
use vynx_agents::{ProviderStatus, RunEvent, probe};

use vynx_core::config::{ProviderConfig, load_project_config};
use vynx_core::{
    ProjectRef, ProviderId, RunKind, RunRecord, RunStatus, RunStore, StepRecord, VynxError, git,
};

use crate::helpers::{log_slug, project_name, provider_cfg};
use crate::ops;
use crate::types::{AppEvent, EventSender, RunControl, RunSpec};

/// Probe all providers in parallel and emit results to the event stream.
pub fn spawn_probes(configs: BTreeMap<ProviderId, ProviderConfig>, tx: EventSender) {
    for provider in ProviderId::ALL {
        let cfg = provider_cfg(&configs, provider);
        let tx = tx.clone();
        tokio::spawn(async move {
            let status: ProviderStatus = probe(provider, &cfg).await;
            let _ = tx.send(AppEvent::ProbeFinished(Box::new(status)));
        });
    }
}

/// Background account quota check. OpenCode does not expose quota via CLI.
pub fn spawn_quotas(configs: BTreeMap<ProviderId, ProviderConfig>, tx: EventSender) {
    for provider in [ProviderId::Codex, ProviderId::Antigravity] {
        let cfg = provider_cfg(&configs, provider);
        let tx = tx.clone();
        tokio::spawn(async move {
            let outcome = vynx_agents::fetch_quota(provider, &cfg).await;
            let _ = tx.send(AppEvent::QuotaUpdated { provider, outcome });
        });
    }
}

/// Execute a run and return the final record and any execution error.
///
/// Before creating a history record, checks:
/// 1. validity of `.vynx/config.json` and project trust;
/// 2. availability of required CLIs (`--version`);
/// 3. clean git working tree when isolated/parallel mode is enabled.
pub async fn execute_run(
    spec: &RunSpec,
    store: &RunStore,
    trust_store_path: &Path,
    control: RunControl,
    tx: &EventSender,
) -> (RunRecord, Option<String>) {
    let single_provider = spec.provider;
    let initial_provider = spec
        .team
        .first()
        .map(|s| s.agent)
        .unwrap_or(single_provider);

    let placeholder_step = StepRecord::new_pending(
        1,
        if spec.team.is_empty() {
            "task"
        } else {
            "placeholder"
        },
        initial_provider,
        spec.access,
        spec.model.clone(),
    );
    let mut record = RunRecord::new_pending(
        spec.id.clone(),
        if spec.team.is_empty() {
            RunKind::Single
        } else {
            RunKind::Team
        },
        spec.task.clone(),
        ProjectRef {
            name: project_name(&spec.project, &vynx_core::config::ProjectConfig::default()),
            path: spec.project.to_string_lossy().into_owned(),
        },
        None,
        vec![placeholder_step],
    );

    let finish_early = |msg: String, rec: &mut RunRecord| {
        rec.finish(RunStatus::Failed, Some(msg.clone()));
        (rec.clone(), Some(msg))
    };

    let project_cfg = match load_project_config(&spec.project) {
        Ok(cfg) => cfg,
        Err(err) => {
            let msg = format!("Failed to read project config (history record not created):\n{err}");
            return finish_early(msg, &mut record);
        }
    };
    if let Err(trust_err) = ops::ensure_trusted(&spec.project, &project_cfg, trust_store_path) {
        let msg = format!("Run rejected (history record not created):\n{trust_err}");
        return finish_early(msg, &mut record);
    }
    record.project.name = project_name(&spec.project, &project_cfg);

    // Preflight check for required CLIs (without writing an empty run to history).
    let mut needed: Vec<ProviderId> = Vec::new();
    if spec.team.is_empty() {
        needed.push(spec.provider);
    } else {
        for step in &spec.team {
            if !needed.contains(&step.agent) {
                needed.push(step.agent);
            }
        }
    }
    let mut unavailable = Vec::new();
    for provider in &needed {
        if *control.cancel.borrow() {
            let msg = "Run cancelled before start".to_string();
            record.finish(RunStatus::Cancelled, Some(msg.clone()));
            return (record, Some(msg));
        }
        let status = probe(*provider, &provider_cfg(&spec.configs, *provider)).await;
        if !status.available {
            unavailable.push(format!(
                "{}: {}",
                provider.title(),
                status.error.as_deref().unwrap_or("not found in PATH")
            ));
        }
    }
    if !unavailable.is_empty() {
        let msg = format!(
            "Some agents are unavailable (history record not created):\n{}\nCheck installation in agent diagnostics",
            unavailable.join("\n")
        );
        return finish_early(msg, &mut record);
    }

    let git_before = git::snapshot(&spec.project);
    let isolated = spec.isolated || spec.parallel;
    let base_commit = if isolated {
        match vynx_core::worktree::ensure_clean_for_worktree(&spec.project) {
            Ok(base) => Some(base),
            Err(err) => {
                let msg = format!("Isolated run not started (history record not created):\n{err}");
                return finish_early(msg, &mut record);
            }
        }
    } else {
        None
    };
    record.git_branch = git_before.branch.clone();
    record.isolated = isolated;
    record.parallel = spec.parallel;
    record.base_commit = base_commit.clone();
    record.steps = if spec.team.is_empty() {
        let mut step =
            StepRecord::new_pending(1, "task", spec.provider, spec.access, spec.model.clone());
        step.log_dir = Some("steps/01-task".to_string());
        step.base_commit = base_commit.clone();
        vec![step]
    } else {
        spec.team
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let mut rec = StepRecord::new_pending(
                    index + 1,
                    step.effective_name(),
                    step.agent,
                    step.effective_access(),
                    provider_cfg(&spec.configs, step.agent).model,
                );
                rec.log_dir = Some(format!("steps/{:02}-{}", index + 1, log_slug(&rec.role)));
                rec.base_commit = base_commit.clone();
                rec
            })
            .collect()
    };

    if let Err(err) = store.create(&record) {
        let msg = format!("Failed to create history record: {err}");
        return finish_early(msg, &mut record);
    }
    let _ = tx.send(AppEvent::RunPrepared {
        run_id: spec.id.clone(),
    });

    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<RunEvent>();
    let forward_tx = tx.clone();
    let forward_id = spec.id.clone();
    let forwarder = tokio::spawn(async move {
        while let Some(event) = events_rx.recv().await {
            if forward_tx
                .send(AppEvent::RunEvent {
                    run_id: forward_id.clone(),
                    event,
                })
                .is_err()
            {
                break;
            }
        }
    });

    let execution = vynx_engine::Execution {
        project: &spec.project,
        configs: &spec.configs,
        team: if spec.team.is_empty() {
            None
        } else {
            Some(spec.team.as_slice())
        },
        timeout: spec.timeout,
        plain_text: false,
        cancel: control.cancel,
        cancel_step: Some(control.cancel_step),
        events: Some(events_tx),
        isolated: spec.isolated,
        parallel: spec.parallel,
        jobs: spec.jobs,
        merge: spec.merge,
    };
    let start_tx = tx.clone();
    let start_id = spec.id.clone();
    let finish_tx = tx.clone();
    let finish_id = spec.id.clone();
    let result = execution
        .execute(
            &mut record,
            store,
            &git_before,
            move |step| {
                let _ = start_tx.send(AppEvent::StepStarted {
                    run_id: start_id.clone(),
                    index: step.index.saturating_sub(1),
                });
            },
            move |step| {
                let _ = finish_tx.send(AppEvent::StepFinished {
                    run_id: finish_id.clone(),
                    step: Box::new(step.clone()),
                });
            },
        )
        .await;
    let _ = forwarder.await;

    if isolated {
        ops::prune_worktrees_quietly(store);
    }

    let exec_error = result.err().map(|e: VynxError| e.to_string());
    (record, exec_error)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    pub fn fake_agent_bin() -> &'static Path {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            let dir =
                std::env::temp_dir().join(format!("vynx-app-fake-agent-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let exe = dir.join(if cfg!(windows) {
                "fake_agent.exe"
            } else {
                "fake_agent"
            });
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("tests")
                .join("fixtures")
                .join("fake_agent.rs");
            let out = std::process::Command::new("rustc")
                .args(["--edition", "2024", "-o"])
                .arg(&exe)
                .arg(&source)
                .output()
                .expect("rustc for fake_agent");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            exe
        })
    }

    /// Temporary root, project directory, `VYNX_HOME`-independent `RunStore`, and trust file path.
    pub struct Fixture {
        pub root: PathBuf,
        pub project: PathBuf,
        pub store: RunStore,
        pub trust_path: PathBuf,
        pub configs: BTreeMap<ProviderId, ProviderConfig>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    pub fn fixture(tag: &str) -> Fixture {
        let root =
            std::env::temp_dir().join(format!("vynx-app-test-{tag}-{}", vynx_core::new_run_id()));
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
        Fixture {
            store: RunStore::new(root.join("history")),
            trust_path: root.join("trusted_projects.json"),
            project,
            root,
            configs,
        }
    }

    pub fn single_spec(fx: &Fixture, task: &str) -> RunSpec {
        RunSpec::single(
            fx.project.clone(),
            fx.configs.clone(),
            ProviderId::Codex,
            task.to_string(),
            vynx_core::AccessMode::ReadOnly,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use test_support::{fixture, single_spec};
    use vynx_core::config::{ProjectConfig, save_project_config};

    #[tokio::test]
    async fn runner_streams_step_lifecycle_and_saves_run() {
        let fx = fixture("ok");
        let (control, _cancel_tx, _step_tx) = RunControl::channel();
        let spec = single_spec(&fx, "Inspect project");
        let (tx, mut rx) = mpsc::unbounded_channel::<AppEvent>();
        let (record, err) = execute_run(&spec, &fx.store, &fx.trust_path, control, &tx).await;
        assert!(err.is_none(), "{err:?}");
        assert_eq!(record.status, RunStatus::Succeeded);
        assert!(
            record
                .last_final_response()
                .unwrap()
                .contains("FAKE codex response")
        );

        let mut kinds = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            match msg {
                AppEvent::RunPrepared { .. } => kinds.push("prepared"),
                AppEvent::StepStarted { .. } => kinds.push("started"),
                AppEvent::StepFinished { .. } => kinds.push("finished"),
                _ => {}
            }
        }
        assert!(kinds.contains(&"prepared"), "{kinds:?}");
        assert!(kinds.contains(&"started"), "{kinds:?}");
        assert!(kinds.contains(&"finished"), "{kinds:?}");
        assert_eq!(
            fx.store.load(&spec.id).unwrap().status,
            RunStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn runner_cancels_running_agent_via_watch_channel() {
        let fx = fixture("cancel");
        let mut spec = single_spec(&fx, "Long task");
        spec.configs.get_mut(&ProviderId::Codex).unwrap().extra_args =
            vec!["--vynx-fake-sleep".into()];
        let (control, cancel_tx, _step_tx) = RunControl::channel();
        let (tx, _rx) = mpsc::unbounded_channel::<AppEvent>();
        let store = fx.store.clone();
        let trust_path = fx.trust_path.clone();
        let handle =
            tokio::spawn(
                async move { execute_run(&spec, &store, &trust_path, control, &tx).await },
            );
        tokio::time::sleep(Duration::from_millis(600)).await;
        let _ = cancel_tx.send(true);
        let (record, _) = tokio::time::timeout(Duration::from_secs(15), handle)
            .await
            .expect("cancellation should finish quickly")
            .unwrap();
        assert_eq!(record.status, RunStatus::Cancelled, "{:?}", record.error);
    }

    #[tokio::test]
    async fn preflight_blocks_missing_binary_without_creating_history() {
        let fx = fixture("missing");
        let mut spec = single_spec(&fx, "x");
        spec.configs.get_mut(&ProviderId::Codex).unwrap().binary =
            Some("definitely-missing-vynx-binary-999".into());
        let (control, _cancel_tx, _step_tx) = RunControl::channel();
        let (tx, _rx) = mpsc::unbounded_channel::<AppEvent>();
        let (record, err) = execute_run(&spec, &fx.store, &fx.trust_path, control, &tx).await;
        assert_eq!(record.status, RunStatus::Failed);
        assert!(err.unwrap().contains("unavailable"));
        assert!(
            fx.store.load(&spec.id).is_err(),
            "history should not be created for unavailable CLI"
        );
    }

    #[tokio::test]
    async fn runner_blocks_untrusted_config_before_history_and_allows_after_grant() {
        let fx = fixture("untrusted");
        let mut cfg = ProjectConfig::template();
        cfg.default_access = Some(vynx_core::AccessMode::WorkspaceWrite);
        save_project_config(&fx.project, &cfg).unwrap();

        let (control, _c, _s) = RunControl::channel();
        let (tx, _rx) = mpsc::unbounded_channel::<AppEvent>();
        let spec = single_spec(&fx, "Modify file");
        let (record, err) = execute_run(&spec, &fx.store, &fx.trust_path, control, &tx).await;
        assert_eq!(record.status, RunStatus::Failed);
        assert!(err.unwrap().contains("not trusted"), "{record:?}");
        assert!(
            fx.store.load(&spec.id).is_err(),
            "record should not be created without trust"
        );

        ops::grant_trust(&fx.trust_path, &fx.project, &cfg).unwrap();
        let (control2, _c2, _s2) = RunControl::channel();
        let (tx2, _rx2) = mpsc::unbounded_channel::<AppEvent>();
        let (record2, err2) = execute_run(&spec, &fx.store, &fx.trust_path, control2, &tx2).await;
        assert_eq!(record2.status, RunStatus::Succeeded, "{err2:?}");
    }
}
