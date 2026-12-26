//! Общий UI-независимый слой приложения VYNX (TUI, CLI и VYNX Studio).
//!
//! Здесь живут оркестрация запусков поверх `vynx-engine` (`execute_run`,
//! `spawn_probes`), синхронные доменные операции с конфигом/доверием/историей
//! (`ops`) и асинхронный [`Controller`] с каналами [`Command`] и [`AppEvent`].
//! Крейт не зависит от терминала (`ratatui`/`crossterm`) или графического UI.

pub mod controller;
pub mod helpers;
pub mod ops;
pub mod runner;
pub mod types;

pub use controller::{Controller, ControllerContext, ControllerHandle};
pub use runner::{execute_run, spawn_probes};
pub use types::{AppEvent, Command, RunControl, RunPurpose, RunSpec, SavedConfig, TrustChange};
