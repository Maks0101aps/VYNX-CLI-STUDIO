use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use vynx_core::{AccessMode, MergeStrategy, ProviderId, RunStatus};

#[derive(Debug, Parser)]
#[command(
    name = "vynx",
    version,
    about = "VYNX — one terminal for Codex, Antigravity, and OpenCode",
    long_about = "VYNX runs installed official agent CLIs (Codex, Antigravity, OpenCode) \
                  from one place: checks availability, runs single tasks and role pipelines, \
                  and records history and modified files. VYNX does not store credentials or \
                  tokens and never calls provider APIs directly.",
    propagate_version = true,
    arg_required_else_help = true,
    subcommand_required = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Interactive Ratatui TUI (`--classic` for line-oriented menu)
    Menu {
        /// Classic line-oriented menu without TUI
        #[arg(long)]
        classic: bool,
    },
    /// Configure project models and roles (`--classic` for line-oriented input)
    Setup {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Classic line-oriented settings input
        #[arg(long)]
        classic: bool,
    },
    /// Token usage statistics from project history
    Usage {
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    /// Query remaining account quotas via installed official CLIs
    Quota(DoctorArgs),
    /// Check whether Codex, Antigravity, and OpenCode are installed and runnable
    Doctor(DoctorArgs),
    /// Show detected agents and launch status
    #[command(visible_alias = "agents")]
    Providers(ProvidersArgs),
    /// Create VYNX configuration for the selected project
    Init(InitArgs),
    /// Run a single agent with a task
    Run(RunArgs),
    /// Role-based agent pipeline (planner → builder → reviewer → ...)
    Team(TeamArgs),
    /// Show run history or details of a single run
    History(HistoryArgs),
    /// Inspect, grant, or revoke trust for a local project configuration
    Trust(TrustArgs),
    /// Isolated worktrees: clean up copies from interrupted runs
    Worktrees(WorktreesArgs),
    /// Inspect effective merged configuration and config file paths
    Config(ConfigArgs),
    /// Manage Model Context Protocol (MCP) servers (.vynx/mcp.json and global)
    Mcp(McpArgs),
    /// Manage reusable agent Skills (.vynx/skills/<name>/SKILL.md and global)
    Skills(SkillsArgs),
    /// Manage external service Connectors (.vynx/connectors.json and global)
    Connectors(ConnectorsArgs),
    /// Check GitHub Releases for a newer VYNX version and optionally download it
    Update(UpdateArgs),
}

#[derive(Debug, Args)]
pub struct ConnectorsArgs {
    #[command(subcommand)]
    pub command: ConnectorsCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConnectorsCommand {
    /// List configured connectors (merged global + project)
    List {
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Add or update an external connector (stores env variable name only)
    Add {
        name: String,
        /// Connector kind (github, linear, slack, jira, notion, postgres, webhook, custom)
        #[arg(long)]
        kind: String,
        /// Environment variable name holding credentials (defaults to kind's standard env var)
        #[arg(long)]
        env_var: Option<String>,
        /// Optional endpoint URL
        #[arg(long)]
        endpoint: Option<String>,
        /// Optional description
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Remove a connector
    Remove {
        name: String,
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Verify environment variable readiness for all enabled connectors
    Check {
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct SkillsArgs {
    #[command(subcommand)]
    pub command: SkillsCommand,
}

#[derive(Debug, Subcommand)]
pub enum SkillsCommand {
    /// List discovered skills (merged global + project)
    List {
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Create or update a SKILL.md entry
    Add {
        name: String,
        #[arg(long)]
        description: String,
        #[arg(long, default_value = "Follow these instructions carefully.")]
        body: String,
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Show the full instructions of a skill
    Show {
        name: String,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Remove a skill directory
    Remove {
        name: String,
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Download the matching release archive into $VYNX_HOME/updates
    #[arg(long)]
    pub download: bool,
    /// Output as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    pub command: McpCommand,
}

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// List configured MCP servers (merged global + project)
    List {
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Add or update an MCP server definition
    Add {
        /// Unique server name (e.g. filesystem, github, postgres)
        name: String,
        /// Command to launch a stdio MCP server
        #[arg(long, conflicts_with = "url")]
        command: Option<String>,
        /// Arguments for the stdio MCP server
        #[arg(long = "arg", value_name = "ARG")]
        args: Vec<String>,
        /// Environment variable names to forward (never raw secret values)
        #[arg(long = "env-key", value_name = "ENV_VAR")]
        env_keys: Vec<String>,
        /// Endpoint URL for an HTTP MCP server
        #[arg(long, conflicts_with = "command")]
        url: Option<String>,
        /// Optional human-readable description
        #[arg(long)]
        description: Option<String>,
        /// Save to global $VYNX_HOME/mcp.json instead of project .vynx/mcp.json
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Remove an MCP server definition
    Remove {
        name: String,
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Enable a disabled MCP server
    Enable {
        name: String,
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Disable an MCP server without removing it
    Disable {
        name: String,
        #[arg(long)]
        global: bool,
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
    /// Export enabled MCP servers as standard {"mcpServers": ...} JSON
    Export {
        #[arg(long, value_name = "PATH", default_value = ".")]
        project: PathBuf,
    },
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show effective merged configuration (global + project)
    Show(ConfigQueryArgs),
    /// Show global and project config file paths
    Path(ConfigQueryArgs),
}

#[derive(Debug, Args)]
pub struct ConfigQueryArgs {
    /// Project directory
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    /// Output as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct WorktreesArgs {
    #[command(subcommand)]
    pub command: WorktreesCommand,
}

#[derive(Debug, Subcommand)]
pub enum WorktreesCommand {
    /// Remove worktrees from finished or orphaned runs (manual/conflict branches are preserved)
    Prune(WorktreesPruneArgs),
}

#[derive(Debug, Args)]
pub struct WorktreesPruneArgs {
    /// Output report as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct TrustArgs {
    /// Project directory
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    /// List trusted projects
    #[arg(long, conflicts_with_all = ["grant", "revoke"])]
    pub list: bool,
    /// Grant trust to the project with its current permissions
    #[arg(long, conflicts_with = "revoke")]
    pub grant: bool,
    /// Revoke trust from the project
    #[arg(long)]
    pub revoke: bool,
    /// Output result as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Include project settings from <PATH>/.vynx/config.json
    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,
    /// Output agent statuses as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ProvidersArgs {
    /// Include project settings from <PATH>/.vynx/config.json
    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,
    /// Output agent statuses as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Project directory
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    /// Overwrite existing project settings
    #[arg(long)]
    pub force: bool,
}

/// Task text: positional argument, --prompt, --task-file, or stdin.
#[derive(Debug, Args)]
pub struct TaskInput {
    /// Task text (alternatives: --prompt, --task-file, or stdin)
    #[arg(value_name = "TASK", conflicts_with_all = ["prompt", "task_file"])]
    pub task: Option<String>,
    /// Task text as a single option
    #[arg(long, value_name = "TEXT", conflicts_with = "task_file")]
    pub prompt: Option<String>,
    /// UTF-8 file containing the task text (alternative to a long argument)
    #[arg(long, value_name = "FILE", conflicts_with = "prompt")]
    pub task_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum AgentArg {
    Codex,
    /// Google Antigravity CLI (`agy`); legacy names `gemini` and `agy` are accepted as aliases.
    #[value(alias = "gemini", alias = "agy")]
    Antigravity,
    Opencode,
    /// Anthropic Claude Code CLI (`claude`).
    #[value(alias = "claude-code")]
    Claude,
    /// Tencent WorkBuddy / CodeBuddy Code CLI (`codebuddy`).
    #[value(alias = "codebuddy", alias = "codebuddy-code", alias = "workbuddy-ai")]
    Workbuddy,
    /// Zhipu AI / Z.ai ZCode CLI (`zcode`, GLM models).
    #[value(alias = "glm", alias = "z-code", alias = "zai")]
    Zcode,
    /// Moonshot AI Kimi Code CLI (`kimi`).
    #[value(alias = "kimi-code", alias = "kimi-cli", alias = "moonshot")]
    Kimi,
    /// Alibaba Qwen Code CLI (`qwen`).
    #[value(alias = "qwen-code", alias = "qwen-cli")]
    Qwen,
    /// GitHub Copilot CLI (`copilot`).
    #[value(alias = "github-copilot", alias = "gh-copilot")]
    Copilot,
    /// Aider AI pair programming CLI (`aider`).
    #[value(alias = "aider-chat")]
    Aider,
    /// Cline autonomous coding CLI (`cline`).
    #[value(alias = "cline-cli")]
    Cline,
    /// Block Goose AI agent CLI (`goose`).
    #[value(alias = "goose-cli", alias = "block-goose")]
    Goose,
    /// Mistral Vibe coding CLI (`vibe`).
    #[value(alias = "mistral", alias = "mistral-vibe")]
    Vibe,
    /// Roo Code CLI (`roo`).
    #[value(alias = "roo-code", alias = "roocode")]
    Roo,
    /// Kilo Code CLI (`kilocode`).
    #[value(alias = "kilocode", alias = "kilo-code")]
    Kilo,
}

impl From<AgentArg> for ProviderId {
    fn from(value: AgentArg) -> Self {
        match value {
            AgentArg::Codex => ProviderId::Codex,
            AgentArg::Antigravity => ProviderId::Antigravity,
            AgentArg::Opencode => ProviderId::Opencode,
            AgentArg::Claude => ProviderId::Claude,
            AgentArg::Workbuddy => ProviderId::Workbuddy,
            AgentArg::Zcode => ProviderId::Zcode,
            AgentArg::Kimi => ProviderId::Kimi,
            AgentArg::Qwen => ProviderId::Qwen,
            AgentArg::Copilot => ProviderId::Copilot,
            AgentArg::Aider => ProviderId::Aider,
            AgentArg::Cline => ProviderId::Cline,
            AgentArg::Goose => ProviderId::Goose,
            AgentArg::Vibe => ProviderId::Vibe,
            AgentArg::Roo => ProviderId::Roo,
            AgentArg::Kilo => ProviderId::Kilo,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum MergeArg {
    /// Automatically merge step branches into the current project branch
    Auto,
    /// Keep step branches for manual merge or cherry-pick
    Manual,
    /// Discard step changes without merging
    None,
}

impl From<MergeArg> for MergeStrategy {
    fn from(value: MergeArg) -> Self {
        match value {
            MergeArg::Auto => MergeStrategy::Auto,
            MergeArg::Manual => MergeStrategy::Manual,
            MergeArg::None => MergeStrategy::None,
        }
    }
}

fn parse_jobs(raw: &str) -> Result<usize, String> {
    let n: usize = raw
        .parse()
        .map_err(|_| format!("--jobs expects a number from 1 to 16, got: {raw}"))?;
    if (1..=16).contains(&n) {
        Ok(n)
    } else {
        Err(format!("--jobs expects a number from 1 to 16, got: {raw}"))
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum AccessArg {
    /// Read-only: agent inspects the project without modifying files
    ReadOnly,
    /// Project edits governed by the underlying CLI's rules
    WorkspaceWrite,
    /// Full access: commands and edits without confirmation (use with care!)
    FullAccess,
}

impl From<AccessArg> for AccessMode {
    fn from(value: AccessArg) -> Self {
        match value {
            AccessArg::ReadOnly => AccessMode::ReadOnly,
            AccessArg::WorkspaceWrite => AccessMode::WorkspaceWrite,
            AccessArg::FullAccess => AccessMode::FullAccess,
        }
    }
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Which agent to run
    #[arg(long, value_enum)]
    pub agent: AgentArg,
    /// Project directory
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    #[command(flatten)]
    pub input: TaskInput,
    /// Access mode (defaults to project config or read-only)
    #[arg(long, value_enum)]
    pub access: Option<AccessArg>,
    /// Agent model (overrides `model` from config)
    #[arg(long, value_name = "MODEL")]
    pub model: Option<String>,
    /// Step timeout in seconds (overrides `timeout_secs` from config; default 600)
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
    /// Compatibility mode: accept plain stdout text as response if CLI does not emit structured JSON
    #[arg(long)]
    pub plain_text: bool,
    /// Run the agent in an isolated git worktree (requires a clean repository)
    #[arg(long)]
    pub isolated: bool,
    /// Continue from a previous saved run by including its task and response as context
    #[arg(long = "continue", value_name = "RUN_ID")]
    pub continue_run: Option<String>,
    /// How to handle worktree changes: auto, manual, or none (requires --isolated)
    #[arg(long, value_enum, requires = "isolated")]
    pub merge: Option<MergeArg>,
    /// Output final run record as JSON (suppresses progress output)
    #[arg(long)]
    pub json: bool,
    /// Suppress progress output and show only the summary
    #[arg(long, short)]
    pub quiet: bool,
}

#[derive(Debug, Args)]
pub struct TeamArgs {
    #[command(subcommand)]
    pub command: TeamCommand,
}

#[derive(Debug, Subcommand)]
pub enum TeamCommand {
    /// Run the role-based agent pipeline from .vynx/config.json
    Run(TeamRunArgs),
}

#[derive(Debug, Args)]
pub struct TeamRunArgs {
    /// Project directory
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub project: PathBuf,
    #[command(flatten)]
    pub input: TaskInput,
    /// Show the team plan and agent availability without running
    #[arg(long)]
    pub plan: bool,
    /// Per-step timeout in seconds (overrides `timeout_secs` from config; default 600)
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
    /// Compatibility mode: accept plain stdout text as response if CLI does not emit structured JSON
    #[arg(long)]
    pub plain_text: bool,
    /// Run independent steps in parallel, each in its own git worktree
    #[arg(long)]
    pub parallel: bool,
    /// Maximum concurrent steps in parallel mode (default 2)
    #[arg(
        long,
        value_name = "N",
        value_parser = parse_jobs,
        requires = "parallel"
    )]
    pub jobs: Option<usize>,
    /// How to handle worktree changes: auto, manual, or none (requires --parallel)
    #[arg(long, value_enum, requires = "parallel")]
    pub merge: Option<MergeArg>,
    /// Output final run record as JSON (suppresses progress output)
    #[arg(long)]
    pub json: bool,
    /// Suppress progress output and show only the summary
    #[arg(long, short)]
    pub quiet: bool,
}

#[derive(Debug, Args)]
pub struct HistoryArgs {
    #[command(subcommand)]
    pub command: Option<HistoryCommand>,
    #[command(flatten)]
    pub list: HistoryListArgs,
}

#[derive(Debug, Args)]
pub struct HistoryListArgs {
    /// Show only runs for this project
    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,
    /// Filter runs by status
    #[arg(long, value_enum)]
    pub status: Option<StatusArg>,
    /// Filter runs whose task or ID contains this text (case-insensitive)
    #[arg(long, value_name = "TEXT")]
    pub search: Option<String>,
    /// Number of most recent runs to show
    #[arg(long, value_name = "N", default_value_t = 20)]
    pub limit: usize,
    /// Output list as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StatusArg {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl From<StatusArg> for RunStatus {
    fn from(value: StatusArg) -> Self {
        match value {
            StatusArg::Pending => RunStatus::Pending,
            StatusArg::Running => RunStatus::Running,
            StatusArg::Succeeded => RunStatus::Succeeded,
            StatusArg::Failed => RunStatus::Failed,
            StatusArg::Cancelled => RunStatus::Cancelled,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Show detailed info for a single run: steps, responses, files, logs
    Show(HistoryShowArgs),
    /// Delete a saved run and its logs by ID
    Delete(HistoryDeleteArgs),
    /// Export a saved run as a Markdown report
    Export(HistoryExportArgs),
    /// Keep only the N most recent runs and delete older history records
    Prune(HistoryPruneArgs),
}

#[derive(Debug, Args)]
pub struct HistoryPruneArgs {
    /// Number of newest runs to keep
    #[arg(long, value_name = "N")]
    pub keep: usize,
    /// Output pruned run IDs as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct HistoryExportArgs {
    /// Run ID to export (e.g. 20261225-143012-a1b2c3)
    pub id: String,
    /// Write Markdown report to a file instead of stdout
    #[arg(long, short, value_name = "FILE")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct HistoryDeleteArgs {
    /// Run ID to delete (e.g. 20261225-143012-a1b2c3)
    pub id: String,
    /// Output deletion result as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct HistoryShowArgs {
    /// Run ID (e.g. 20261225-143012-a1b2c3)
    pub id: String,
    /// Output run record as JSON
    #[arg(long)]
    pub json: bool,
    /// Output only the final response text (useful for pipelines)
    #[arg(long = "final", conflicts_with = "json")]
    pub final_only: bool,
    /// Show saved step diffs (for worktree runs)
    #[arg(long)]
    pub diff: bool,
}
