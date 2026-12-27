//! Official CLI adapters for VYNX.
//!
//! `vynx-agents` does not call provider APIs and does not store tokens: it
//! locates the installed CLI, builds its arguments, spawns the process
//! directly (without a shell), and parses structured output into common events.

pub mod adapter;
pub mod aider;
pub mod antigravity;
pub mod classify;
pub mod claude;
pub mod cline;
pub mod codex;
pub mod copilot;
pub mod goose;
pub mod install;
pub mod kilo;
pub mod kimi;
pub mod lsp;
pub mod opencode;
pub mod parser;
pub mod process;
mod process_tree;
pub mod quota;
pub mod qwen;
pub mod roo;
pub mod update;
pub mod vibe;
pub mod workbuddy;
pub mod zcode;

use vynx_core::ProviderId;

pub use adapter::{
    AgentAdapter, AgentError, CliVersion, Invocation, InvocationContext, VersionCompatibility,
};
pub use aider::AiderAdapter;
pub use antigravity::AntigravityAdapter;
pub use classify::classify_failure;
pub use claude::ClaudeAdapter;
pub use cline::ClineAdapter;
pub use codex::CodexAdapter;
pub use copilot::CopilotAdapter;
pub use goose::GooseAdapter;
pub use kilo::KiloAdapter;
pub use kimi::KimiAdapter;
pub use lsp::{LspStatus, detect_lsp};
pub use opencode::OpenCodeAdapter;
pub use parser::{AgentEvent, OutputParser, ParseOutcome, strip_ansi};
pub use process::{
    AgentRunRequest, DEFAULT_STEP_TIMEOUT_SECS, ProviderStatus, RunEvent, StepOutcome, probe,
    resolve_binary, run_agent,
};
pub use quota::{QuotaReport, QuotaWindow, fetch_quota};
pub use qwen::QwenAdapter;
pub use roo::RooAdapter;
pub use update::{UpdateInfo, check_latest_release, download_release};
pub use vibe::VibeAdapter;
pub use workbuddy::WorkbuddyAdapter;
pub use zcode::ZcodeAdapter;

static CODEX: CodexAdapter = CodexAdapter;
static ANTIGRAVITY: AntigravityAdapter = AntigravityAdapter;
static OPENCODE: OpenCodeAdapter = OpenCodeAdapter;
static CLAUDE: ClaudeAdapter = ClaudeAdapter;
static WORKBUDDY: WorkbuddyAdapter = WorkbuddyAdapter;
static ZCODE: ZcodeAdapter = ZcodeAdapter;
static KIMI: KimiAdapter = KimiAdapter;
static QWEN: QwenAdapter = QwenAdapter;
static COPILOT: CopilotAdapter = CopilotAdapter;
static AIDER: AiderAdapter = AiderAdapter;
static CLINE: ClineAdapter = ClineAdapter;
static GOOSE: GooseAdapter = GooseAdapter;
static VIBE: VibeAdapter = VibeAdapter;
static ROO: RooAdapter = RooAdapter;
static KILO: KiloAdapter = KiloAdapter;

/// Adapter for the selected provider.
pub fn adapter_for(provider: ProviderId) -> &'static dyn AgentAdapter {
    match provider {
        ProviderId::Codex => &CODEX,
        ProviderId::Antigravity => &ANTIGRAVITY,
        ProviderId::Opencode => &OPENCODE,
        ProviderId::Claude => &CLAUDE,
        ProviderId::Workbuddy => &WORKBUDDY,
        ProviderId::Zcode => &ZCODE,
        ProviderId::Kimi => &KIMI,
        ProviderId::Qwen => &QWEN,
        ProviderId::Copilot => &COPILOT,
        ProviderId::Aider => &AIDER,
        ProviderId::Cline => &CLINE,
        ProviderId::Goose => &GOOSE,
        ProviderId::Vibe => &VIBE,
        ProviderId::Roo => &ROO,
        ProviderId::Kilo => &KILO,
    }
}
