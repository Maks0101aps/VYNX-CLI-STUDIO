//! Адаптеры официальных CLI для VYNX.
//!
//! `vynx-agents` не обращается к API провайдеров и не хранит токены: модуль
//! находит установленный CLI, собирает для него аргументы, запускает процесс
//! напрямую (без shell) и разбирает структурированный вывод в общие события.

pub mod adapter;
pub mod classify;
pub mod codex;
pub mod gemini;
pub mod install;
pub mod opencode;
pub mod parser;
pub mod process;
mod process_tree;

use vynx_core::ProviderId;

pub use adapter::{
    AgentAdapter, AgentError, CliVersion, Invocation, InvocationContext, VersionCompatibility,
};
pub use classify::classify_failure;
pub use codex::CodexAdapter;
pub use gemini::GeminiAdapter;
pub use opencode::OpenCodeAdapter;
pub use parser::{AgentEvent, OutputParser, ParseOutcome, strip_ansi};
pub use process::{
    AgentRunRequest, DEFAULT_STEP_TIMEOUT_SECS, ProviderStatus, RunEvent, StepOutcome, probe,
    resolve_binary, run_agent,
};

static CODEX: CodexAdapter = CodexAdapter;
static GEMINI: GeminiAdapter = GeminiAdapter;
static OPENCODE: OpenCodeAdapter = OpenCodeAdapter;

/// Адаптер для выбранного провайдера.
pub fn adapter_for(provider: ProviderId) -> &'static dyn AgentAdapter {
    match provider {
        ProviderId::Codex => &CODEX,
        ProviderId::Gemini => &GEMINI,
        ProviderId::Opencode => &OPENCODE,
    }
}
