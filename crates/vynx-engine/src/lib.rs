//! Execution shared by terminal and desktop clients.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use vynx_agents::{AgentRunRequest, DEFAULT_STEP_TIMEOUT_SECS, RunEvent, StepOutcome, run_agent};
use vynx_core::config::{ProviderConfig, TeamStepConfig};
use vynx_core::git;
use vynx_core::roles::{PreviousOutput, build_step_prompt};
use vynx_core::worktree::{self, MergeBranchOutcome};
use vynx_core::{
    MergeReport, MergeStatus, MergeStrategy, ProviderId, RunRecord, RunStatus, RunStore, StepMerge,
    StepRecord, VynxError, now_rfc3339,
};

fn provider_cfg(
    configs: &BTreeMap<ProviderId, ProviderConfig>,
    provider: ProviderId,
) -> ProviderConfig {
    configs.get(&provider).cloned().unwrap_or_default()
}

/// Step timeout: `--timeout` takes precedence over config, otherwise the default is used.
pub fn step_timeout(cli_timeout: Option<u64>, config: &ProviderConfig) -> u64 {
    cli_timeout
        .or(config.timeout_secs)
        .unwrap_or(DEFAULT_STEP_TIMEOUT_SECS)
        .max(1)
}

fn apply_outcome(step: &mut StepRecord, outcome: StepOutcome) {
    step.status = outcome.status;
    step.finished_at = Some(now_rfc3339());
    step.duration_ms = Some(outcome.duration_ms);
    step.exit_code = outcome.exit_code;
    step.final_response = outcome.final_response;
    step.error = outcome.error;
    step.failure_kind = outcome.failure_kind;
    step.hint = outcome.hint;
    step.usage = outcome.usage;
}

/// Forwards global run cancellation and per-step cancellation into a separate
/// `watch` channel monitored by `run_agent`.
async fn forward_step_cancel(
    mut global: watch::Receiver<bool>,
    mut per_step: Option<watch::Receiver<Option<usize>>>,
    step_number: usize,
    out: watch::Sender<bool>,
) {
    let mut global_alive = true;
    loop {
        let step_cancelled = per_step
            .as_ref()
            .is_some_and(|rx| *rx.borrow() == Some(step_number));
        if *global.borrow() || step_cancelled {
            let _ = out.send(true);
            return;
        }
        if !global_alive && per_step.is_none() {
            return;
        }
        let step_wait = async {
            match per_step.as_mut() {
                Some(rx) => rx.changed().await.is_ok(),
                None => std::future::pending::<bool>().await,
            }
        };
        if global_alive {
            tokio::select! {
                changed = global.changed() => {
                    if changed.is_err() {
                        global_alive = false;
                    }
                }
                step_ok = step_wait => {
                    if !step_ok {
                        per_step = None;
                    }
                }
            }
        } else {
            let step_ok = step_wait.await;
            if !step_ok {
                per_step = None;
            }
        }
    }
}

/// Prompt for an independent step without outputs from previous steps.
fn independent_prompt(team: Option<&[TeamStepConfig]>, index: usize, task: &str) -> String {
    match team {
        Some(team) => build_step_prompt(&team[index], task, &[]),
        None => task.to_string(),
    }
}

pub struct Execution<'a> {
    pub project: &'a Path,
    pub configs: &'a BTreeMap<ProviderId, ProviderConfig>,
    pub team: Option<&'a [TeamStepConfig]>,
    pub timeout: Option<u64>,
    pub plain_text: bool,
    pub cancel: watch::Receiver<bool>,
    /// Cancels a single step from the UI: `Some(1-based step number)`.
    pub cancel_step: Option<watch::Receiver<Option<usize>>>,
    pub events: Option<mpsc::UnboundedSender<RunEvent>>,
    /// Isolated run in a worktree (`vynx run --isolated`).
    pub isolated: bool,
    /// Independent team steps in parallel, each in its own worktree
    /// (`vynx team run --parallel`).
    pub parallel: bool,
    /// Maximum number of concurrent steps in parallel mode.
    pub jobs: usize,
    /// Strategy for handling worktree changes after steps complete.
    pub merge: MergeStrategy,
}

impl Execution<'_> {
    pub async fn execute(
        self,
        record: &mut RunRecord,
        store: &RunStore,
        before: &git::GitSnapshot,
        mut started: impl FnMut(&StepRecord),
        mut finished: impl FnMut(&StepRecord),
    ) -> Result<(), VynxError> {
        if record.steps.is_empty() || self.team.map_or(1, |t| t.len()) != record.steps.len() {
            return Err(VynxError::message(
                "Execution plan does not match run steps",
            ));
        }
        if self.isolated || self.parallel {
            self.execute_isolated(record, store, before, &mut started, &mut finished)
                .await
        } else {
            self.execute_in_place(record, store, before, &mut started, &mut finished)
                .await
        }
    }

    /// Standard sequential execution directly in the project working tree.
    async fn execute_in_place(
        &self,
        record: &mut RunRecord,
        store: &RunStore,
        before: &git::GitSnapshot,
        started: &mut impl FnMut(&StepRecord),
        finished: &mut impl FnMut(&StepRecord),
    ) -> Result<(), VynxError> {
        let mut status = RunStatus::Succeeded;
        let mut error = None;
        for index in 0..record.steps.len() {
            if *self.cancel.borrow() {
                status = RunStatus::Cancelled;
                error = Some("run cancelled by user".into());
                break;
            }
            let prompt = if let Some(team) = self.team {
                let previous: Vec<_> = record.steps[..index]
                    .iter()
                    .map(|s| PreviousOutput {
                        index: s.index,
                        role: &s.role,
                        agent: s.agent,
                        response: s.final_response.as_deref(),
                    })
                    .collect();
                build_step_prompt(&team[index], &record.task, &previous)
            } else {
                record.task.clone()
            };
            let step_number = record.steps[index].index;
            let agent = record.steps[index].agent;
            let access = record.steps[index].access;
            let model = record.steps[index].model.clone();
            let log_dir = store
                .run_dir(&record.id)
                .join(record.steps[index].log_dir.as_deref().unwrap_or("steps"));
            {
                let step = &mut record.steps[index];
                step.prompt = prompt.clone();
                step.status = RunStatus::Running;
                step.started_at = Some(now_rfc3339());
            }
            store.save(record)?;
            started(&record.steps[index]);
            let config = provider_cfg(self.configs, agent);
            let timeout_secs = step_timeout(self.timeout, &config);
            let plain_text = self.plain_text || config.plain_text;
            let (step_cancel_tx, step_cancel_rx) = watch::channel(false);
            let forwarder = tokio::spawn(forward_step_cancel(
                self.cancel.clone(),
                self.cancel_step.clone(),
                step_number,
                step_cancel_tx,
            ));
            let outcome = run_agent(AgentRunRequest {
                provider: agent,
                project: self.project.to_path_buf(),
                prompt,
                access,
                model_override: model,
                plain_text,
                timeout_secs,
                config,
                log_dir,
                cancel: step_cancel_rx,
                events: self.events.clone(),
            })
            .await;
            forwarder.abort();
            status = outcome.status;
            let step = &mut record.steps[index];
            apply_outcome(step, outcome);
            finished(step);
            if status != RunStatus::Succeeded {
                error = if self.team.is_none() {
                    step.error.clone()
                } else if status == RunStatus::Cancelled {
                    Some(format!("cancelled at step {} ({})", step.index, step.role))
                } else {
                    Some(format!(
                        "step {} ({}) — {}",
                        step.index,
                        step.role,
                        step.error.as_deref().unwrap_or("unknown error")
                    ))
                };
                break;
            }
            store.save(record)?;
        }
        record.changes = git::changed_files(before, &git::snapshot(self.project));
        record.finish(status, error);
        store.save(record)
    }

    /// Execution in isolated worktrees: single agent (`--isolated`) or
    /// independent team steps in parallel (`--parallel`).
    async fn execute_isolated(
        &self,
        record: &mut RunRecord,
        store: &RunStore,
        before: &git::GitSnapshot,
        started: &mut impl FnMut(&StepRecord),
        finished: &mut impl FnMut(&StepRecord),
    ) -> Result<(), VynxError> {
        let root = worktree::worktrees_root();
        let base_commit = match worktree::ensure_clean_for_worktree(self.project) {
            Ok(base) => base,
            Err(err) => {
                record.finish(RunStatus::Failed, Some(err.to_string()));
                store.save(record)?;
                return Ok(());
            }
        };
        record.isolated = true;
        record.parallel = self.parallel;
        record.base_commit = Some(base_commit.clone());
        for step in &mut record.steps {
            step.base_commit = Some(base_commit.clone());
        }
        store.save(record)?;

        let run_id = record.id.clone();
        let total = record.steps.len();
        let jobs = if self.parallel { self.jobs.max(1) } else { 1 };
        let mut set: JoinSet<(usize, StepOutcome)> = JoinSet::new();
        let mut next = 0usize;
        let mut failed_any = false;
        let mut cancelled_any = false;
        let mut errors: Vec<String> = Vec::new();

        while next < total || !set.is_empty() {
            while next < total && set.len() < jobs && !*self.cancel.borrow() {
                let index = next;
                next += 1;
                let prompt = independent_prompt(self.team, index, &record.task);
                let step_number = record.steps[index].index;
                let role = record.steps[index].role.clone();
                let agent = record.steps[index].agent;
                let access = record.steps[index].access;
                let model = record.steps[index].model.clone();
                let log_dir = store
                    .run_dir(&run_id)
                    .join(record.steps[index].log_dir.as_deref().unwrap_or("steps"));
                let created = worktree::create_worktree(
                    self.project,
                    &root,
                    &run_id,
                    step_number,
                    &role,
                    &base_commit,
                );
                match created {
                    Ok(created) => {
                        {
                            let step = &mut record.steps[index];
                            step.prompt = prompt.clone();
                            step.base_commit = Some(base_commit.clone());
                            step.status = RunStatus::Running;
                            step.started_at = Some(now_rfc3339());
                            step.worktree_path = Some(created.path.to_string_lossy().into_owned());
                            step.worktree_branch = Some(created.branch.clone());
                        }
                        store.save(record)?;
                        started(&record.steps[index]);
                        let config = provider_cfg(self.configs, agent);
                        let timeout_secs = step_timeout(self.timeout, &config);
                        let plain_text = self.plain_text || config.plain_text;
                        let (step_cancel_tx, step_cancel_rx) = watch::channel(false);
                        let forwarder = tokio::spawn(forward_step_cancel(
                            self.cancel.clone(),
                            self.cancel_step.clone(),
                            step_number,
                            step_cancel_tx,
                        ));
                        let worktree_path: PathBuf = created.path;
                        let events = self.events.clone();
                        set.spawn(async move {
                            let outcome = run_agent(AgentRunRequest {
                                provider: agent,
                                project: worktree_path,
                                prompt,
                                access,
                                model_override: model,
                                plain_text,
                                timeout_secs,
                                config,
                                log_dir,
                                cancel: step_cancel_rx,
                                events,
                            })
                            .await;
                            forwarder.abort();
                            (index, outcome)
                        });
                    }
                    Err(err) => {
                        let message = err.to_string();
                        {
                            let step = &mut record.steps[index];
                            step.prompt = prompt;
                            step.status = RunStatus::Failed;
                            step.finished_at = Some(now_rfc3339());
                            step.error = Some(message.clone());
                        }
                        failed_any = true;
                        errors.push(format!(
                            "step {} ({}) — {}",
                            record.steps[index].index, record.steps[index].role, message
                        ));
                        store.save(record)?;
                        finished(&record.steps[index]);
                    }
                }
            }

            if set.is_empty() {
                if next < total {
                    // Run was cancelled before remaining steps started.
                    while next < total {
                        let index = next;
                        next += 1;
                        {
                            let step = &mut record.steps[index];
                            step.status = RunStatus::Cancelled;
                            step.finished_at = Some(now_rfc3339());
                            step.error = Some("step not started: run cancelled by user".into());
                        }
                        cancelled_any = true;
                        store.save(record)?;
                        finished(&record.steps[index]);
                    }
                }
                break;
            }

            match set.join_next().await {
                Some(Ok((index, outcome))) => {
                    {
                        let step = &mut record.steps[index];
                        apply_outcome(step, outcome);
                        match step.status {
                            RunStatus::Failed => {
                                failed_any = true;
                                errors.push(format!(
                                    "step {} ({}) — {}",
                                    step.index,
                                    step.role,
                                    step.error.as_deref().unwrap_or("unknown error")
                                ));
                            }
                            RunStatus::Cancelled => cancelled_any = true,
                            _ => {}
                        }
                    }
                    // Commit worktree changes even on error/cancellation
                    // to preserve partial results in the report and diff.
                    let worktree_path = record.steps[index]
                        .worktree_path
                        .as_deref()
                        .map(PathBuf::from);
                    if let Some(path) = worktree_path {
                        let message = format!(
                            "vynx: {} step {} ({})",
                            run_id, record.steps[index].index, record.steps[index].role
                        );
                        match worktree::commit_worktree_changes(&path, &base_commit, &message) {
                            Ok(commit) => {
                                let step = &mut record.steps[index];
                                step.commit = commit.commit;
                                step.changes = commit.changes;
                                step.diff = commit.diff;
                            }
                            Err(err) => {
                                let step = &mut record.steps[index];
                                step.status = RunStatus::Failed;
                                step.error =
                                    Some(format!("failed to commit worktree changes: {err}"));
                                failed_any = true;
                                errors.push(format!(
                                    "step {} ({}) — {}",
                                    step.index,
                                    step.role,
                                    step.error.as_deref().unwrap_or("worktree error")
                                ));
                            }
                        }
                    }
                    store.save(record)?;
                    finished(&record.steps[index]);
                }
                Some(Err(join_err)) => {
                    failed_any = true;
                    errors.push(format!("internal step execution error: {join_err}"));
                    if let Some(step) = record
                        .steps
                        .iter_mut()
                        .find(|s| s.status == RunStatus::Running && s.finished_at.is_none())
                    {
                        step.status = RunStatus::Failed;
                        step.finished_at = Some(now_rfc3339());
                        step.error = Some(format!("internal step execution error: {join_err}"));
                    }
                    store.save(record)?;
                }
                None => break,
            }
        }

        // Merge results and clean up worktrees.
        let global_cancelled = *self.cancel.borrow();
        let report = apply_merge(
            self.project,
            &root,
            record,
            &base_commit,
            self.merge,
            !global_cancelled,
        )?;
        let merge_failed = !report.status.is_success();
        if merge_failed {
            failed_any = true;
            if let Some(message) = report.message.clone() {
                if report.status == MergeStatus::Conflict && !report.conflicts.is_empty() {
                    errors.push(format!(
                        "{message} Conflicting files: {}.",
                        report.conflicts.join(", ")
                    ));
                } else {
                    errors.push(message);
                }
            }
        }
        record.merge = Some(report);
        record.changes = git::changed_files(before, &git::snapshot(self.project));
        store.save(record)?;

        let (status, error) = if global_cancelled || (cancelled_any && !failed_any) {
            let message = if global_cancelled {
                "run cancelled by user".to_string()
            } else {
                record
                    .steps
                    .iter()
                    .find(|s| s.status == RunStatus::Cancelled)
                    .map(|s| format!("cancelled at step {} ({})", s.index, s.role))
                    .unwrap_or_else(|| "run cancelled by user".into())
            };
            (RunStatus::Cancelled, Some(message))
        } else if failed_any {
            let message = if self.team.is_none() && errors.len() == 1 {
                record
                    .steps
                    .iter()
                    .find_map(|s| s.error.clone())
                    .or_else(|| errors.first().cloned())
            } else if errors.is_empty() {
                Some("run failed".to_string())
            } else {
                Some(errors.join("; "))
            };
            (RunStatus::Failed, message)
        } else {
            (RunStatus::Succeeded, None)
        };
        record.finish(status, error);
        store.save(record)
    }
}

/// Merge step branches into the project according to the strategy and remove worktrees.
///
/// Branches are preserved only for `manual`, `conflict`, and `failed` statuses —
/// the user merges or deletes them manually. For `merged` and `skipped`, branches
/// are deleted along with their worktrees.
fn apply_merge(
    project: &Path,
    root: &Path,
    record: &mut RunRecord,
    base_commit: &str,
    strategy: MergeStrategy,
    allow_auto_merge: bool,
) -> Result<MergeReport, VynxError> {
    let mut current_head = base_commit.to_string();
    let mut steps_report: Vec<StepMerge> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();
    let mut stop_merging = false;
    let mut merge_error: Option<String> = None;

    for step in &record.steps {
        let Some(branch) = step.worktree_branch.clone() else {
            continue;
        };
        let commit = step.commit.clone();
        let succeeded = step.status == RunStatus::Succeeded;
        let has_changes = commit.is_some();
        let mut entry = StepMerge {
            step_index: step.index,
            role: step.role.clone(),
            branch: branch.clone(),
            commit: commit.clone(),
            status: MergeStatus::Skipped,
            conflicts: Vec::new(),
            message: None,
        };
        match strategy {
            MergeStrategy::None => {
                entry.status = MergeStatus::Skipped;
                entry.message = Some(if has_changes {
                    "changes discarded (none strategy)".into()
                } else {
                    "no changes".into()
                });
            }
            MergeStrategy::Manual => {
                if succeeded && has_changes {
                    entry.status = MergeStatus::Manual;
                    entry.message = Some(format!(
                        "branch preserved: git merge {branch} or git cherry-pick {}",
                        worktree::short_commit(commit.as_deref().unwrap_or_default())
                    ));
                } else if !has_changes {
                    entry.status = MergeStatus::Skipped;
                    entry.message = Some("no changes".into());
                } else {
                    entry.status = MergeStatus::Skipped;
                    entry.message = Some("step did not succeed — branch not preserved".into());
                }
            }
            MergeStrategy::Auto => {
                if !succeeded {
                    entry.status = MergeStatus::Skipped;
                    entry.message = Some(if has_changes {
                        "step did not succeed — changes not merged".into()
                    } else {
                        "no changes".into()
                    });
                } else if !has_changes {
                    entry.status = MergeStatus::Skipped;
                    entry.message = Some("no changes".into());
                } else if !allow_auto_merge {
                    entry.status = MergeStatus::Skipped;
                    entry.message = Some("run cancelled — changes not merged".into());
                } else if stop_merging {
                    entry.status = MergeStatus::Manual;
                    entry.message = Some(format!(
                        "merge deferred; branch preserved: git merge {branch} or git cherry-pick {}",
                        worktree::short_commit(commit.as_deref().unwrap_or_default())
                    ));
                } else {
                    match worktree::merge_branch(project, &branch, &current_head) {
                        MergeBranchOutcome::Merged {
                            commit: merge_commit,
                        } => {
                            entry.status = MergeStatus::Merged;
                            entry.message = Some(format!(
                                "merged into project ({}), temporary branch deleted",
                                worktree::short_commit(&merge_commit)
                            ));
                            current_head = merge_commit;
                        }
                        MergeBranchOutcome::Conflict { files } => {
                            entry.status = MergeStatus::Conflict;
                            entry.conflicts = files.clone();
                            entry.message =
                                Some(format!("conflict; branch preserved: git merge {branch}"));
                            for file in &files {
                                if !conflicts.contains(file) {
                                    conflicts.push(file.clone());
                                }
                            }
                            stop_merging = true;
                        }
                        MergeBranchOutcome::Failed { message } => {
                            entry.status = MergeStatus::Failed;
                            entry.message =
                                Some(format!("{message}; branch preserved: git merge {branch}"));
                            if merge_error.is_none() {
                                merge_error = Some(message);
                            }
                            stop_merging = true;
                        }
                    }
                }
            }
        }
        steps_report.push(entry);
    }

    let any_conflict = steps_report
        .iter()
        .any(|s| s.status == MergeStatus::Conflict);
    let any_failed = steps_report.iter().any(|s| s.status == MergeStatus::Failed);
    let any_manual = steps_report.iter().any(|s| s.status == MergeStatus::Manual);
    let status = if any_conflict {
        MergeStatus::Conflict
    } else if any_failed {
        MergeStatus::Failed
    } else if strategy == MergeStrategy::Manual && any_manual {
        MergeStatus::Manual
    } else if strategy == MergeStrategy::None
        || (strategy == MergeStrategy::Auto && !allow_auto_merge)
    {
        MergeStatus::Skipped
    } else {
        MergeStatus::Merged
    };

    let mut message = match status {
        MergeStatus::Conflict => {
            let branch = steps_report
                .iter()
                .find(|s| s.status == MergeStatus::Conflict)
                .map(|s| s.branch.clone())
                .unwrap_or_default();
            Some(format!(
                "Merge conflict. Resolve manually: git merge {branch} (or git cherry-pick <commit>), then delete temporary vynx-* branches."
            ))
        }
        MergeStatus::Failed => Some(
            merge_error.unwrap_or_else(|| "failed to merge worktree changes".into()),
        ),
        MergeStatus::Manual => Some(
            "Step branches preserved. Merge them manually (git merge <branch> or git cherry-pick <commit>)."
                .into(),
        ),
        MergeStatus::Skipped if strategy == MergeStrategy::None => Some(
            "Step changes were neither merged nor preserved (none strategy).".into(),
        ),
        MergeStatus::Skipped => {
            Some("Run cancelled — step changes were not merged.".into())
        }
        MergeStatus::Merged => {
            if steps_report
                .iter()
                .any(|s| s.status == MergeStatus::Merged)
            {
                Some("Step changes merged into the current project branch.".into())
            } else {
                Some("No changes in worktrees — nothing to merge.".into())
            }
        }
    };

    // Clean up worktrees; preserve branches for manual / conflict / failed.
    let mut cleanup_errors: Vec<String> = Vec::new();
    for step in &record.steps {
        let (Some(path), Some(branch)) = (
            step.worktree_path.as_deref().map(Path::new),
            step.worktree_branch.as_deref(),
        ) else {
            continue;
        };
        let preserved = steps_report
            .iter()
            .find(|entry| entry.step_index == step.index)
            .is_some_and(|entry| {
                !matches!(entry.status, MergeStatus::Merged | MergeStatus::Skipped)
            });
        if let Err(err) = worktree::remove_worktree(project, root, path, branch, !preserved) {
            cleanup_errors.push(err.to_string());
        }
    }
    if !cleanup_errors.is_empty() {
        let suffix = format!(
            " Failed to remove some worktrees: {}",
            cleanup_errors.join("; ")
        );
        message = Some(format!("{}{}", message.unwrap_or_default(), suffix));
    }

    Ok(MergeReport {
        strategy,
        status,
        base_commit: base_commit.to_string(),
        steps: steps_report,
        conflicts,
        message,
    })
}
