//! VYNX core library.
//!
//! Contains no process execution or UI: only models, configuration, role
//! templates, run history, and git change snapshots shared by CLI and Studio.

pub mod config;
pub mod connectors;
pub mod editor;
pub mod error;
pub mod git;
pub mod mcp;
pub mod model;
pub mod roles;
pub mod run;
pub mod skills;
pub mod store;
pub mod trust;
pub mod worktree;

/// Display version of VYNX, sourced directly from workspace Cargo.toml.
pub const VYNX_VERSION: &str = env!("CARGO_PKG_VERSION");

pub use error::VynxError;
pub use model::{
    AccessMode, FailureKind, InstallKind, MergeStatus, MergeStrategy, ModelPreset, ProviderId,
    ProviderMeta, RunKind, RunStatus,
};
pub use roles::{TEAM_PRESETS, TeamPreset};
pub use run::{
    FileChange, MergeReport, ProjectRef, RunRecord, StepMerge, StepRecord, Usage, format_duration,
    now_rfc3339,
};
pub use store::{RunStore, history_dir, new_run_id, state_home};
