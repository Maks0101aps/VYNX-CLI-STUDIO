//! Shared UI-agnostic application layer for VYNX (TUI, CLI, and VYNX Studio).
//!
//! Houses run orchestration on top of `vynx-engine` (`execute_run`,
//! `spawn_probes`), synchronous domain operations for config/trust/history
//! (`ops`), and the async [`Controller`] with [`Command`] and [`AppEvent`] channels.
//! This crate has no dependency on terminal (`ratatui`/`crossterm`) or GUI crates.

pub mod controller;
pub mod helpers;
pub mod ops;
pub mod runner;
pub mod types;

pub use controller::{Controller, ControllerContext, ControllerHandle};
pub use runner::{execute_run, spawn_probes, spawn_quotas};
pub use types::{AppEvent, Command, RunControl, RunPurpose, RunSpec, SavedConfig, TrustChange};
