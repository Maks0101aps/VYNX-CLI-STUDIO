//! Execution shared by terminal and desktop clients.
use std::collections::BTreeMap;
use std::path::Path;
use tokio::sync::{mpsc, watch};
use vynx_agents::{AgentRunRequest, DEFAULT_STEP_TIMEOUT_SECS, RunEvent, StepOutcome, run_agent};
use vynx_core::config::{ProviderConfig, TeamStepConfig};
use vynx_core::git;
use vynx_core::roles::{PreviousOutput, build_step_prompt};
use vynx_core::{ProviderId, RunRecord, RunStatus, RunStore, StepRecord, VynxError, now_rfc3339};

fn provider_cfg(
    configs: &BTreeMap<ProviderId, ProviderConfig>,
    provider: ProviderId,
) -> ProviderConfig {
    configs.get(&provider).cloned().unwrap_or_default()
}

/// Лимит времени шага: `--timeout` важнее конфига, иначе значение по умолчанию.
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

pub struct Execution<'a> {
    pub project: &'a Path,
    pub configs: &'a BTreeMap<ProviderId, ProviderConfig>,
    pub team: Option<&'a [TeamStepConfig]>,
    pub timeout: Option<u64>,
    pub plain_text: bool,
    pub cancel: watch::Receiver<bool>,
    pub events: Option<mpsc::UnboundedSender<RunEvent>>,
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
            return Err(VynxError::message("План не совпадает с шагами запуска"));
        }
        let mut status = RunStatus::Succeeded;
        let mut error = None;
        for index in 0..record.steps.len() {
            if *self.cancel.borrow() {
                status = RunStatus::Cancelled;
                error = Some("запуск остановлен пользователем".into());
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
            let step = &mut record.steps[index];
            step.prompt = prompt.clone();
            step.status = RunStatus::Running;
            step.started_at = Some(now_rfc3339());
            store.save(record)?;
            let step = &record.steps[index];
            started(step);
            let config = provider_cfg(self.configs, step.agent);
            let outcome = run_agent(AgentRunRequest {
                provider: step.agent,
                project: self.project.to_path_buf(),
                prompt,
                access: step.access,
                model_override: step.model.clone(),
                plain_text: self.plain_text || config.plain_text,
                timeout_secs: step_timeout(self.timeout, &config),
                config,
                log_dir: store
                    .run_dir(&record.id)
                    .join(step.log_dir.as_deref().unwrap_or("steps")),
                cancel: self.cancel.clone(),
                events: self.events.clone(),
            })
            .await;
            status = outcome.status;
            let step = &mut record.steps[index];
            apply_outcome(step, outcome);
            finished(step);
            if status != RunStatus::Succeeded {
                error = if self.team.is_none() {
                    step.error.clone()
                } else if status == RunStatus::Cancelled {
                    Some(format!(
                        "остановлено на шаге {} ({})",
                        step.index, step.role
                    ))
                } else {
                    Some(format!(
                        "шаг {} ({}) — {}",
                        step.index,
                        step.role,
                        step.error.as_deref().unwrap_or("неизвестная ошибка")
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
}
