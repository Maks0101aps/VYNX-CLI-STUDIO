//! VYNX core library.
//!
//! Contains no process execution or UI: only models, configuration, role
//! templates, run history, and git change snapshots shared by CLI and Studio.

pub mod config;
pub mod error;
pub mod git;
pub mod model;
pub mod roles;
pub mod run;
pub mod store;
pub mod trust;
pub mod worktree;

/// Display version of VYNX (Cargo requires three-part SemVer, so the
/// user-facing version is stored in a separate constant).
pub const VYNX_VERSION: &str = "0.4.0.1";

pub use error::VynxError;
pub use model::{
    AccessMode, FailureKind, MergeStatus, MergeStrategy, ProviderId, RunKind, RunStatus,
};
pub use run::{
    FileChange, MergeReport, ProjectRef, RunRecord, StepMerge, StepRecord, Usage, format_duration,
    now_rfc3339,
};
pub use store::{RunStore, history_dir, new_run_id, state_home};
