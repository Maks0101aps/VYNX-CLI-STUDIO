//! Async UI-agnostic controller with `Command` → `AppEvent` channels.
//!
//! The UI thread (TUI or Slint event loop) sends commands over `mpsc` and reads
//! events; `Controller` manages `RunStore`, the trust store, the `Execution`
//! engine, and `watch`-based cancellation for runs and individual steps.
use std::collections::BTreeMap;
use std::path::PathBuf;

use tokio::sync::{mpsc, watch};
use vynx_core::RunStore;
use vynx_core::config::load_project_config;
use vynx_core::trust;

use crate::ops;
use crate::runner::{execute_run, spawn_probes, spawn_quotas};
use crate::types::{AppEvent, Command, RunControl};

/// Shared state context used by the controller and run tasks.
#[derive(Debug, Clone)]
pub struct ControllerContext {
    pub store: RunStore,
    pub trust_store_path: PathBuf,
}

impl ControllerContext {
    pub fn new(store: RunStore, trust_store_path: PathBuf) -> Self {
        Self {
            store,
            trust_store_path,
        }
    }

    /// Default paths from environment (`$VYNX_HOME` or `~/.vynx`).
    pub fn from_env() -> Self {
        Self {
            store: RunStore::from_env(),
            trust_store_path: trust::trust_store_path(),
        }
    }
}

/// UI entry points into the controller: command sender and event receiver.
pub struct ControllerHandle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub events: mpsc::UnboundedReceiver<AppEvent>,
}

impl ControllerHandle {
    /// Send a command. Returns `false` if the controller loop has already stopped.
    pub fn send(&self, command: Command) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Wait for the next event from the controller.
    pub async fn next_event(&mut self) -> Option<AppEvent> {
        self.events.recv().await
    }

    /// Stop the controller loop and signal cancellation to active runs.
    pub fn shutdown(&self) {
        let _ = self.send(Command::Shutdown);
    }
}

struct ActiveHandles {
    cancel: watch::Sender<bool>,
    cancel_step: watch::Sender<Option<usize>>,
}

impl ActiveHandles {
    fn cancel_all(&self) {
        let _ = self.cancel.send(true);
    }
}

/// Factory and async loop for the controller.
pub struct Controller;

impl Controller {
    /// Spawn the controller loop as a background `tokio` task.
    ///
    /// The loop exits on `Command::Shutdown` or when all command senders
    /// (`ControllerHandle.commands` and clones) are dropped; in both cases
    /// active runs receive a cancellation signal, and already-started tasks
    /// finish saving their `RunRecord` and sending `RunCompleted` to `events`.
    pub fn spawn(ctx: ControllerContext) -> ControllerHandle {
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Command>();
        let (event_tx, event_rx) = mpsc::unbounded_channel::<AppEvent>();
        let (done_tx, mut done_rx) = mpsc::unbounded_channel::<String>();

        tokio::spawn(async move {
            let mut active: BTreeMap<String, ActiveHandles> = BTreeMap::new();
            loop {
                tokio::select! {
                    maybe_cmd = cmd_rx.recv() => {
                        let Some(command) = maybe_cmd else {
                            for handle in active.values() {
                                handle.cancel_all();
                            }
                            break;
                        };
                        match command {
                            Command::StartRun(spec) => {
                                let (control, cancel, cancel_step) = RunControl::channel();
                                active.insert(
                                    spec.id.clone(),
                                    ActiveHandles { cancel, cancel_step },
                                );
                                let run_id = spec.id.clone();
                                let store = ctx.store.clone();
                                let trust_path = ctx.trust_store_path.clone();
                                let events = event_tx.clone();
                                let done = done_tx.clone();
                                tokio::spawn(async move {
                                    let (record, exec_error) = execute_run(
                                        &spec,
                                        &store,
                                        &trust_path,
                                        control,
                                        &events,
                                    )
                                    .await;
                                    let _ = events.send(AppEvent::RunCompleted {
                                        run_id: record.id.clone(),
                                        record: Box::new(record),
                                        exec_error,
                                    });
                                    let _ = done.send(run_id);
                                });
                            }
                            Command::CancelRun { run_id } => {
                                if let Some(handle) = active.get(&run_id) {
                                    let _ = handle.cancel.send(true);
                                }
                            }
                            Command::CancelStep { run_id, step } => {
                                if let Some(handle) = active.get(&run_id) {
                                    let _ = handle.cancel_step.send(Some(step));
                                }
                            }
                            Command::CancelAll => {
                                for handle in active.values() {
                                    handle.cancel_all();
                                }
                            }
                            Command::RefreshProbes { configs } => {
                                spawn_probes(configs, event_tx.clone());
                            }
                            Command::RefreshQuotas { configs } => {
                                spawn_quotas(configs, event_tx.clone());
                            }
                            Command::GrantTrust { project, config } => {
                                let trust_path = ctx.trust_store_path.clone();
                                let events = event_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let outcome = ops::grant_trust(&trust_path, &project, &config)
                                        .map_err(|e| e.to_string());
                                    let _ = events.send(AppEvent::TrustUpdated { project, outcome });
                                });
                            }
                            Command::RevokeTrust { project } => {
                                let trust_path = ctx.trust_store_path.clone();
                                let events = event_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let cfg = load_project_config(&project).unwrap_or_default();
                                    let outcome = ops::revoke_trust(&trust_path, &project, &cfg)
                                        .map_err(|e| e.to_string());
                                    let _ = events.send(AppEvent::TrustUpdated { project, outcome });
                                });
                            }
                            Command::SaveConfig { project, config, expected_original } => {
                                let trust_path = ctx.trust_store_path.clone();
                                let events = event_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let outcome = ops::save_project_config_checked(
                                        &project,
                                        &config,
                                        expected_original,
                                        &trust_path,
                                    );
                                    let _ = events.send(AppEvent::ConfigSaved { project, outcome });
                                });
                            }
                            Command::LoadHistory { project, limit } => {
                                let store = ctx.store.clone();
                                let events = event_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let outcome = ops::list_history(
                                        &store,
                                        project.as_deref(),
                                        limit,
                                    )
                                    .map_err(|e| e.to_string());
                                    let _ = events.send(AppEvent::HistoryLoaded { project, outcome });
                                });
                            }
                            Command::DeleteRun { id } => {
                                let store = ctx.store.clone();
                                let events = event_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let outcome = store.delete(&id).map_err(|e| e.to_string());
                                    let _ = events.send(AppEvent::RunDeleted { id, outcome });
                                });
                            }
                            Command::PruneWorktrees => {
                                let store = ctx.store.clone();
                                let events = event_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let outcome = ops::prune_worktrees(&store)
                                        .map_err(|e| e.to_string());
                                    let _ = events.send(AppEvent::WorktreesPruned { outcome });
                                });
                            }
                            Command::CheckUpdate => {
                                let events = event_tx.clone();
                                tokio::spawn(async move {
                                    let outcome = vynx_agents::check_latest_release().await;
                                    let _ = events.send(AppEvent::UpdateChecked { outcome });
                                });
                            }
                            Command::DownloadUpdate(info) => {
                                let events = event_tx.clone();
                                tokio::spawn(async move {
                                    let outcome = vynx_agents::download_release(&info).await;
                                    let _ = events.send(AppEvent::UpdateDownloaded { outcome });
                                });
                            }
                            Command::Shutdown => {
                                for handle in active.values() {
                                    handle.cancel_all();
                                }
                                break;
                            }
                        }
                    }
                    Some(done_id) = done_rx.recv() => {
                        active.remove(&done_id);
                    }
                }
            }
        });

        ControllerHandle {
            commands: cmd_tx,
            events: event_rx,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::test_support::{fixture, single_spec};
    use std::time::Duration;
    use vynx_core::config::ProjectConfig;
    use vynx_core::{AccessMode, ProviderId, RunStatus};

    async fn next_with_timeout(handle: &mut ControllerHandle) -> AppEvent {
        tokio::time::timeout(Duration::from_secs(20), handle.next_event())
            .await
            .expect("controller should emit an event before timeout")
            .expect("event channel should not close prematurely")
    }

    #[tokio::test]
    async fn controller_streams_run_lifecycle_via_channels() {
        let fx = fixture("ctrl-run");
        let mut ctrl = Controller::spawn(ControllerContext::new(
            fx.store.clone(),
            fx.trust_path.clone(),
        ));
        let spec = single_spec(&fx, "Inspect project via controller");
        let run_id = spec.id.clone();
        assert!(ctrl.send(Command::StartRun(spec)));

        let mut prepared = false;
        let mut started = false;
        let mut finished_step = false;
        loop {
            match next_with_timeout(&mut ctrl).await {
                AppEvent::RunPrepared { run_id: id } if id == run_id => prepared = true,
                AppEvent::StepStarted { run_id: id, index } if id == run_id => {
                    assert_eq!(index, 0);
                    started = true;
                }
                AppEvent::StepFinished { run_id: id, .. } if id == run_id => {
                    finished_step = true;
                }
                AppEvent::RunCompleted {
                    run_id: id,
                    record,
                    exec_error,
                } if id == run_id => {
                    assert!(exec_error.is_none(), "{exec_error:?}");
                    assert_eq!(record.status, RunStatus::Succeeded);
                    break;
                }
                _ => {}
            }
        }
        assert!(prepared && started && finished_step);
        assert_eq!(fx.store.load(&run_id).unwrap().status, RunStatus::Succeeded);
        ctrl.shutdown();
    }

    #[tokio::test]
    async fn controller_cancels_run_by_command() {
        let fx = fixture("ctrl-cancel");
        let mut spec = single_spec(&fx, "Long task via controller");
        spec.configs.get_mut(&ProviderId::Codex).unwrap().extra_args =
            vec!["--vynx-fake-sleep".into()];
        let run_id = spec.id.clone();
        let mut ctrl = Controller::spawn(ControllerContext::new(
            fx.store.clone(),
            fx.trust_path.clone(),
        ));
        assert!(ctrl.send(Command::StartRun(spec)));

        // Wait for the step to start, then cancel the run via controller command.
        loop {
            if let AppEvent::StepStarted { run_id: id, .. } = next_with_timeout(&mut ctrl).await
                && id == run_id
            {
                break;
            }
        }
        assert!(ctrl.send(Command::CancelRun {
            run_id: run_id.clone()
        }));

        loop {
            if let AppEvent::RunCompleted {
                run_id: id, record, ..
            } = next_with_timeout(&mut ctrl).await
                && id == run_id
            {
                assert_eq!(record.status, RunStatus::Cancelled, "{:?}", record.error);
                break;
            }
        }
        ctrl.shutdown();
    }

    #[tokio::test]
    async fn controller_cancels_one_step_while_other_parallel_steps_continue() {
        use std::process::Command as ProcessCommand;
        use vynx_core::MergeStrategy;
        use vynx_core::config::TeamStepConfig;
        use vynx_core::roles::RoleKind;

        let mut fx = fixture("ctrl-cancel-step");
        fx.configs.insert(
            ProviderId::Antigravity,
            vynx_core::config::ProviderConfig {
                binary: Some(
                    crate::runner::test_support::fake_agent_bin()
                        .to_string_lossy()
                        .into_owned(),
                ),
                ..Default::default()
            },
        );
        fx.configs.get_mut(&ProviderId::Codex).unwrap().extra_args =
            vec!["--vynx-fake-sleep".into()];

        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "user.name", "Test"],
            vec!["commit", "--allow-empty", "-qm", "init"],
        ] {
            let ok = ProcessCommand::new("git")
                .args(&args)
                .current_dir(&fx.project)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        }

        let team = vec![
            TeamStepConfig::new(RoleKind::Reviewer, ProviderId::Codex, AccessMode::ReadOnly),
            TeamStepConfig::new(
                RoleKind::Reviewer,
                ProviderId::Antigravity,
                AccessMode::ReadOnly,
            ),
        ];
        let mut spec = single_spec(&fx, "Parallel task cancelling the first step");
        spec.team = team;
        spec.provider = ProviderId::Codex;
        spec.isolated = true;
        spec.parallel = true;
        spec.jobs = 2;
        spec.merge = MergeStrategy::Auto;

        let run_id = spec.id.clone();
        let mut ctrl = Controller::spawn(ControllerContext::new(
            fx.store.clone(),
            fx.trust_path.clone(),
        ));
        assert!(ctrl.send(Command::StartRun(spec)));

        let mut started_steps = Vec::new();
        while started_steps.len() < 2 {
            if let AppEvent::StepStarted { run_id: id, index } = next_with_timeout(&mut ctrl).await
                && id == run_id
            {
                started_steps.push(index);
            }
        }
        started_steps.sort_unstable();
        assert_eq!(started_steps, vec![0, 1]);

        // Step in Command::CancelStep is 1-based (matching StepRecord.index).
        assert!(ctrl.send(Command::CancelStep {
            run_id: run_id.clone(),
            step: 1,
        }));

        let record = loop {
            if let AppEvent::RunCompleted {
                run_id: id, record, ..
            } = next_with_timeout(&mut ctrl).await
                && id == run_id
            {
                break record;
            }
        };
        assert_eq!(record.steps[0].status, RunStatus::Cancelled, "{record:?}");
        assert_eq!(record.steps[1].status, RunStatus::Succeeded, "{record:?}");
        ctrl.shutdown();
    }

    #[tokio::test]
    async fn controller_handles_trust_config_and_history_commands() {
        let fx = fixture("ctrl-ops");
        let mut ctrl = Controller::spawn(ControllerContext::new(
            fx.store.clone(),
            fx.trust_path.clone(),
        ));
        let cfg = ProjectConfig {
            default_access: Some(AccessMode::WorkspaceWrite),
            ..Default::default()
        };
        assert!(ctrl.send(Command::SaveConfig {
            project: fx.project.clone(),
            config: cfg.clone(),
            expected_original: None,
        }));

        let saved_cfg = loop {
            if let AppEvent::ConfigSaved { project, outcome } = next_with_timeout(&mut ctrl).await {
                assert_eq!(project, fx.project);
                let saved = outcome.expect("config should save");
                assert!(!saved.trust_state.allowed());
                break saved.config;
            }
        };

        assert!(ctrl.send(Command::GrantTrust {
            project: fx.project.clone(),
            config: saved_cfg.clone(),
        }));
        loop {
            if let AppEvent::TrustUpdated { project, outcome } = next_with_timeout(&mut ctrl).await
            {
                assert_eq!(project, fx.project);
                assert!(outcome.expect("trust should be granted").state.allowed());
                break;
            }
        }

        assert!(ctrl.send(Command::LoadHistory {
            project: None,
            limit: 10
        }));
        loop {
            if let AppEvent::HistoryLoaded { outcome, .. } = next_with_timeout(&mut ctrl).await {
                assert!(outcome.expect("history should load").is_empty());
                break;
            }
        }

        assert!(ctrl.send(Command::RevokeTrust {
            project: fx.project.clone()
        }));
        loop {
            if let AppEvent::TrustUpdated { outcome, .. } = next_with_timeout(&mut ctrl).await {
                assert!(outcome.expect("trust should be revoked").removed);
                break;
            }
        }
        ctrl.shutdown();
    }
}
