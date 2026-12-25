//! Ядро VYNX.
//!
//! Здесь нет запуска процессов и интерфейса: только общие для CLI и Studio
//! модели, настройки, шаблоны ролей, история запусков и снимки изменений git.

pub mod config;
pub mod error;
pub mod git;
pub mod model;
pub mod roles;
pub mod run;
pub mod store;
pub mod trust;

pub use error::VynxError;
pub use model::{AccessMode, FailureKind, ProviderId, RunKind, RunStatus};
pub use run::{FileChange, ProjectRef, RunRecord, StepRecord, Usage, format_duration, now_rfc3339};
pub use store::{RunStore, history_dir, new_run_id, state_home};
