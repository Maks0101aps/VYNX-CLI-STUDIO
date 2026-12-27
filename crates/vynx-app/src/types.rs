//! Command, event, and run parameter types for the controller.
use std::collections::BTreeMap;
use std::path::PathBuf;

use tokio::sync::{mpsc, watch};
use vynx_agents::{ProviderStatus, QuotaReport, RunEvent, UpdateInfo};
use vynx_core::config::{ProjectConfig, ProviderConfig, TeamStepConfig};
use vynx_core::trust::TrustState;
use vynx_core::worktree::PruneReport;
use vynx_core::{AccessMode, MergeStrategy, ProviderId, RunRecord, StepRecord};

/// Purpose of a UI-initiated run: chat, team chain, or access check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunPurpose {
    Chat,
    Team,
    AccessCheck(ProviderId),
}

/// Parameters for a single run (plain data, without cancellation channels).
///
/// Cancellation channels are created and owned by [`crate::Controller`] (or by
/// callers of `execute_run` via [`RunControl`]), so cancellation flows through controller commands.
#[derive(Debug, Clone)]
pub struct RunSpec {
    pub id: String,
    pub purpose: RunPurpose,
    pub project: PathBuf,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    /// Empty for a single-agent run; otherwise the team pipeline plan.
    pub team: Vec<TeamStepConfig>,
    pub task: String,
    pub provider: ProviderId,
    pub model: Option<String>,
    pub access: AccessMode,
    /// Isolated run in a worktree (single agent or parallel team).
    pub isolated: bool,
    /// Run independent team steps in parallel.
    pub parallel: bool,
    /// Maximum number of concurrent steps.
    pub jobs: usize,
    /// Strategy for merging worktree results.
    pub merge: MergeStrategy,
    /// Per-step timeout in seconds (`None` uses provider config or default).
    pub timeout: Option<u64>,
}

impl RunSpec {
    /// Single-step run for one agent.
    pub fn single(
        project: PathBuf,
        configs: BTreeMap<ProviderId, ProviderConfig>,
        provider: ProviderId,
        task: String,
        access: AccessMode,
    ) -> Self {
        Self {
            id: vynx_core::new_run_id(),
            purpose: RunPurpose::Chat,
            project,
            configs,
            team: Vec::new(),
            task,
            provider,
            model: None,
            access,
            isolated: false,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            timeout: None,
        }
    }
}

/// Receiver ends of `watch` channels for run-level and per-step cancellation (1-based step index).
#[derive(Debug, Clone)]
pub struct RunControl {
    pub cancel: watch::Receiver<bool>,
    pub cancel_step: watch::Receiver<Option<usize>>,
}

impl RunControl {
    /// Create a pair of channels and return `(control, global_cancel_tx, step_cancel_tx)`.
    pub fn channel() -> (Self, watch::Sender<bool>, watch::Sender<Option<usize>>) {
        let (cancel_tx, cancel) = watch::channel(false);
        let (step_tx, cancel_step) = watch::channel(None);
        (
            Self {
                cancel,
                cancel_step,
            },
            cancel_tx,
            step_tx,
        )
    }
}

/// Commands sent from UI to the async [`crate::Controller`].
#[derive(Debug)]
pub enum Command {
    /// Run team steps or a single agent in a background task. Before starting,
    /// the controller verifies project trust.
    StartRun(RunSpec),
    /// Cancel a specific active run (`run_id`).
    CancelRun { run_id: String },
    /// Cancel a single step of an active run (`step` is 1-based).
    CancelStep { run_id: String, step: usize },
    /// Cancel all active runs (other controller tasks remain active).
    CancelAll,
    /// Probe all provider CLI versions in the background using the given configs.
    RefreshProbes {
        configs: BTreeMap<ProviderId, ProviderConfig>,
    },
    /// Check remaining account quotas in the background via official CLIs.
    RefreshQuotas {
        configs: BTreeMap<ProviderId, ProviderConfig>,
    },
    /// Grant trust to the project's current permissions.
    GrantTrust {
        project: PathBuf,
        config: ProjectConfig,
    },
    /// Revoke trust for the project.
    RevokeTrust { project: PathBuf },
    /// Save project config after checking it was not modified externally since reading.
    SaveConfig {
        project: PathBuf,
        config: ProjectConfig,
        expected_original: Option<Vec<u8>>,
    },
    /// Load run history (filtered to `p` when `project = Some(p)`).
    LoadHistory {
        project: Option<PathBuf>,
        limit: usize,
    },
    /// Delete a saved run directory and its logs by ID.
    DeleteRun { id: String },
    /// Remove orphaned worktrees and temporary branches.
    PruneWorktrees,
    /// Check GitHub Releases for a newer VYNX version.
    CheckUpdate,
    /// Download a previously detected VYNX release asset into `$VYNX_HOME/updates`.
    DownloadUpdate(UpdateInfo),
    /// Cancel active runs and stop the controller loop. Running tasks finish
    /// saving their `RunRecord` and emit `RunCompleted` while the receiver is alive.
    Shutdown,
}

/// Successful result of a trust command.
#[derive(Debug, Clone)]
pub struct TrustChange {
    pub state: TrustState,
    pub message: String,
    /// For revoke: whether an existing trust rule was removed.
    pub removed: bool,
}

/// Successful result of saving a project configuration.
#[derive(Debug, Clone)]
pub struct SavedConfig {
    pub config: ProjectConfig,
    pub original: Option<Vec<u8>>,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    pub trust_state: TrustState,
}

/// Events emitted by the controller back to the UI.
///
/// The first six variants mirror the former `TuiMsg` lifecycle, allowing
/// both the TUI state model and Studio to consume the same stream.
#[derive(Debug)]
pub enum AppEvent {
    ProbeFinished(Box<ProviderStatus>),
    RunPrepared {
        run_id: String,
    },
    /// `index` is a 0-based step index (matching the UI `steps` array).
    StepStarted {
        run_id: String,
        index: usize,
    },
    StepFinished {
        run_id: String,
        step: Box<StepRecord>,
    },
    RunEvent {
        run_id: String,
        event: RunEvent,
    },
    RunCompleted {
        run_id: String,
        record: Box<RunRecord>,
        exec_error: Option<String>,
    },
    TrustUpdated {
        project: PathBuf,
        outcome: Result<TrustChange, String>,
    },
    ConfigSaved {
        project: PathBuf,
        outcome: Result<SavedConfig, String>,
    },
    HistoryLoaded {
        project: Option<PathBuf>,
        outcome: Result<Vec<RunRecord>, String>,
    },
    WorktreesPruned {
        outcome: Result<PruneReport, String>,
    },
    QuotaUpdated {
        provider: ProviderId,
        outcome: Result<QuotaReport, String>,
    },
    RunDeleted {
        id: String,
        outcome: Result<(), String>,
    },
    UpdateChecked {
        outcome: Result<Option<UpdateInfo>, String>,
    },
    UpdateDownloaded {
        outcome: Result<PathBuf, String>,
    },
}

/// Helper alias for the outgoing event channel in the runner.
pub(crate) type EventSender = mpsc::UnboundedSender<AppEvent>;
