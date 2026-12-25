//! Фоновое выполнение запусков через `vynx-engine` и фоновая проверка CLI.
use std::collections::BTreeMap;

use tokio::sync::mpsc;
use vynx_agents::{ProviderStatus, RunEvent, probe};

use super::app::{RunSpec, TuiMsg};
use crate::commands::{project_name, provider_cfg, safe_slug};
use vynx_core::config::ProviderConfig;
use vynx_core::{ProjectRef, ProviderId, RunKind, RunRecord, RunStore, StepRecord, VynxError, git};

/// Проверить все три провайдера параллельно и отправить результаты в TUI.
pub fn spawn_probes(
    configs: BTreeMap<ProviderId, ProviderConfig>,
    tx: mpsc::UnboundedSender<TuiMsg>,
) {
    for provider in vynx_core::ProviderId::ALL {
        let cfg = configs.get(&provider).cloned().unwrap_or_default();
        let tx = tx.clone();
        tokio::spawn(async move {
            let status: ProviderStatus = probe(provider, &cfg).await;
            let _ = tx.send(TuiMsg::ProbeFinished(Box::new(status)));
        });
    }
}

/// Выполнить запуск в фоновой задаче и вернуть управление в TUI по завершении.
pub fn spawn_run(spec: RunSpec, store: RunStore, tx: mpsc::UnboundedSender<TuiMsg>) {
    tokio::spawn(async move {
        let (done_record, exec_error) = execute_run(&spec, &store, &tx).await;
        let _ = tx.send(TuiMsg::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(done_record),
            exec_error,
        });
    });
}

async fn execute_run(
    spec: &RunSpec,
    store: &RunStore,
    tx: &mpsc::UnboundedSender<TuiMsg>,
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
        rec.finish(vynx_core::RunStatus::Failed, Some(msg.clone()));
        (rec.clone(), Some(msg))
    };

    // Предварительная проверка доступности нужных CLI (как в обычном CLI — без записи пустого запуска).
    let mut needed: Vec<vynx_core::ProviderId> = Vec::new();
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
        if *spec.cancel.borrow() {
            let msg = "Запуск отменён до старта".to_string();
            record.finish(vynx_core::RunStatus::Cancelled, Some(msg.clone()));
            return (record, Some(msg));
        }
        let status = probe(*provider, &provider_cfg(&spec.configs, *provider)).await;
        if !status.available {
            unavailable.push(format!(
                "{}: {}",
                provider.title(),
                status.error.as_deref().unwrap_or("не найден в PATH")
            ));
        }
    }
    if !unavailable.is_empty() {
        let msg = format!(
            "Часть агентов недоступна (запись в истории не создана):\n{}\nПроверьте установку: пункт 3 «Диагностика»",
            unavailable.join("\n")
        );
        return finish_early(msg, &mut record);
    }

    let project_cfg = vynx_core::config::load_project_config(&spec.project).unwrap_or_default();
    let git_before = git::snapshot(&spec.project);
    let isolated = spec.isolated || spec.parallel;
    let base_commit = if isolated {
        match vynx_core::worktree::ensure_clean_for_worktree(&spec.project) {
            Ok(base) => Some(base),
            Err(err) => {
                let msg =
                    format!("Изолированный запуск не начат (запись в истории не создана):\n{err}");
                return finish_early(msg, &mut record);
            }
        }
    } else {
        None
    };
    record.project.name = project_name(&spec.project, &project_cfg);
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
                rec.log_dir = Some(format!("steps/{:02}-{}", index + 1, safe_slug(&rec.role)));
                rec.base_commit = base_commit.clone();
                rec
            })
            .collect()
    };

    if let Err(err) = store.create(&record) {
        let msg = format!("Не удалось создать запись в истории: {err}");
        return finish_early(msg, &mut record);
    }
    let _ = tx.send(TuiMsg::RunPrepared {
        run_id: spec.id.clone(),
    });

    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<RunEvent>();
    let forward_tx = tx.clone();
    let forward_id = spec.id.clone();
    let forwarder = tokio::spawn(async move {
        while let Some(event) = events_rx.recv().await {
            if forward_tx
                .send(TuiMsg::RunEvent {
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
        timeout: None,
        plain_text: false,
        cancel: spec.cancel.clone(),
        cancel_step: Some(spec.cancel_step.clone()),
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
                let _ = start_tx.send(TuiMsg::StepStarted {
                    run_id: start_id.clone(),
                    index: step.index.saturating_sub(1),
                });
            },
            move |step| {
                let _ = finish_tx.send(TuiMsg::StepFinished {
                    run_id: finish_id.clone(),
                    step: Box::new(step.clone()),
                });
            },
        )
        .await;
    let _ = forwarder.await;

    if isolated {
        crate::commands::prune_worktrees_quietly(store);
    }

    let exec_error = result.err().map(|e: VynxError| e.to_string());
    (record, exec_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::RunPurpose;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::time::Duration;
    use tokio::sync::watch;
    use vynx_core::{AccessMode, MergeStrategy, RunStatus};

    fn fake_agent_bin() -> &'static Path {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            let dir =
                std::env::temp_dir().join(format!("vynx-tui-runner-fake-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let exe = dir.join(if cfg!(windows) {
                "fake_agent.exe"
            } else {
                "fake_agent"
            });
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("fake_agent.rs");
            let out = std::process::Command::new("rustc")
                .args(["--edition", "2024", "-o"])
                .arg(&exe)
                .arg(&source)
                .output()
                .expect("rustc для fake_agent");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            exe
        })
    }

    fn setup(tag: &str) -> (PathBuf, BTreeMap<ProviderId, ProviderConfig>, RunStore) {
        let root = std::env::temp_dir().join(format!(
            "vynx-runner-test-{tag}-{}",
            vynx_core::new_run_id()
        ));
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
        let store = RunStore::new(root.join("history"));
        (project, configs, store)
    }

    #[tokio::test]
    async fn runner_streams_step_lifecycle_and_saves_run() {
        let (project, configs, store) = setup("ok");
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let (_step_tx, step_rx) = watch::channel(None);
        let spec = RunSpec {
            id: vynx_core::new_run_id(),
            purpose: RunPurpose::Chat,
            project: project.clone(),
            configs,
            team: Vec::new(),
            task: "Проверь проект".into(),
            provider: ProviderId::Codex,
            model: None,
            access: AccessMode::ReadOnly,
            isolated: false,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            cancel: cancel_rx,
            cancel_step: step_rx,
        };
        let (tx, mut rx) = mpsc::unbounded_channel::<TuiMsg>();
        let (record, err) = execute_run(&spec, &store, &tx).await;
        assert!(err.is_none(), "{err:?}");
        assert_eq!(record.status, RunStatus::Succeeded);
        assert!(
            record
                .last_final_response()
                .unwrap()
                .contains("FAKE codex ответ")
        );

        let mut kinds = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            match msg {
                TuiMsg::RunPrepared { .. } => kinds.push("prepared"),
                TuiMsg::StepStarted { .. } => kinds.push("started"),
                TuiMsg::StepFinished { .. } => kinds.push("finished"),
                _ => {}
            }
        }
        assert!(kinds.contains(&"prepared"), "{kinds:?}");
        assert!(kinds.contains(&"started"), "{kinds:?}");
        assert!(kinds.contains(&"finished"), "{kinds:?}");
        assert_eq!(store.load(&spec.id).unwrap().status, RunStatus::Succeeded);
        std::fs::remove_dir_all(project.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn runner_cancels_running_agent_via_watch_channel() {
        let (project, mut configs, store) = setup("cancel");
        configs.get_mut(&ProviderId::Codex).unwrap().extra_args = vec!["--vynx-fake-sleep".into()];
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (_step_tx, step_rx) = watch::channel(None);
        let spec = RunSpec {
            id: vynx_core::new_run_id(),
            purpose: RunPurpose::Chat,
            project: project.clone(),
            configs,
            team: Vec::new(),
            task: "Долгая задача".into(),
            provider: ProviderId::Codex,
            model: None,
            access: AccessMode::ReadOnly,
            isolated: false,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            cancel: cancel_rx,
            cancel_step: step_rx,
        };
        let (tx, _rx) = mpsc::unbounded_channel::<TuiMsg>();
        let handle = tokio::spawn(async move { execute_run(&spec, &store, &tx).await });
        tokio::time::sleep(Duration::from_millis(600)).await;
        let _ = cancel_tx.send(true);
        let (record, _) = tokio::time::timeout(Duration::from_secs(15), handle)
            .await
            .expect("отмена должна завершиться быстро")
            .unwrap();
        assert_eq!(record.status, RunStatus::Cancelled, "{:?}", record.error);
        std::fs::remove_dir_all(project.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn preflight_blocks_missing_binary_without_creating_history() {
        let (project, mut configs, store) = setup("missing");
        configs.get_mut(&ProviderId::Codex).unwrap().binary =
            Some("definitely-missing-vynx-binary-999".into());
        let (_tx, cancel_rx) = watch::channel(false);
        let (_step_tx, step_rx) = watch::channel(None);
        let spec = RunSpec {
            id: vynx_core::new_run_id(),
            purpose: RunPurpose::Chat,
            project: project.clone(),
            configs,
            team: Vec::new(),
            task: "x".into(),
            provider: ProviderId::Codex,
            model: None,
            access: AccessMode::ReadOnly,
            isolated: false,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            cancel: cancel_rx,
            cancel_step: step_rx,
        };
        let (tx, _rx) = mpsc::unbounded_channel::<TuiMsg>();
        let (record, err) = execute_run(&spec, &store, &tx).await;
        assert_eq!(record.status, RunStatus::Failed);
        assert!(err.unwrap().contains("недоступна"));
        assert!(
            store.load(&spec.id).is_err(),
            "история не создаётся для недоступного CLI"
        );
        std::fs::remove_dir_all(project.parent().unwrap()).unwrap();
    }
}
