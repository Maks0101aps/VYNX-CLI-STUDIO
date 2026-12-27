use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// How an official CLI provider is distributed and installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallKind {
    /// Installed into VYNX's isolated npm prefix.
    Npm,
    /// Installed via the vendor's official installer script.
    OfficialScript,
    /// Installed by the user via Python (`pip` / `uv tool`).
    PipUv,
    /// Installed manually from the vendor's release page / docs.
    Manual,
}

impl InstallKind {
    /// Whether VYNX Studio can run an automated in-app install/update.
    pub const fn auto_installable(self) -> bool {
        matches!(self, InstallKind::Npm | InstallKind::OfficialScript)
    }

    pub const fn label(self) -> &'static str {
        match self {
            InstallKind::Npm => "npm",
            InstallKind::OfficialScript => "official installer",
            InstallKind::PipUv => "pip / uv",
            InstallKind::Manual => "manual",
        }
    }
}

/// Curated example model entry shown in model pickers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelPreset {
    pub id: &'static str,
    pub detail: &'static str,
}

/// Single source of truth for a CLI provider's metadata, UI presentation,
/// install method, and curated model presets.
#[derive(Debug, Clone, Copy)]
pub struct ProviderMeta {
    pub id: ProviderId,
    pub as_str: &'static str,
    pub default_program: &'static str,
    pub title: &'static str,
    pub package: &'static str,
    pub install_kind: InstallKind,
    pub install_command: &'static str,
    pub login_hint: &'static str,
    pub color_rgb: (u8, u8, u8),
    pub model_hint: &'static str,
    pub manual_model_detail: &'static str,
    pub presets: &'static [ModelPreset],
}

/// Official CLIs that VYNX can launch.
///
/// `ProviderId` is not a model or an account, but a specific installed
/// program. Authentication and model selection remain on the CLI side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderId {
    Codex,
    /// Google Antigravity CLI (`agy`). The legacy name `gemini` is accepted
    /// when reading configs and maps to this provider.
    #[serde(alias = "gemini", alias = "agy")]
    Antigravity,
    Opencode,
    /// Anthropic Claude Code CLI (`claude`).
    #[serde(alias = "claude-code")]
    Claude,
    /// Tencent WorkBuddy / CodeBuddy Code CLI (`codebuddy`).
    #[serde(alias = "codebuddy", alias = "codebuddy-code", alias = "workbuddy-ai")]
    Workbuddy,
    /// Zhipu AI / Z.ai ZCode CLI (`zcode`, GLM models).
    #[serde(alias = "glm", alias = "z-code", alias = "zai")]
    Zcode,
    /// Moonshot AI Kimi Code CLI (`kimi`).
    #[serde(alias = "kimi-code", alias = "kimi-cli", alias = "moonshot")]
    Kimi,
    /// Alibaba Qwen Code CLI (`qwen`).
    #[serde(alias = "qwen-code", alias = "qwen-cli")]
    Qwen,
    /// GitHub Copilot CLI (`copilot`).
    #[serde(alias = "github-copilot", alias = "gh-copilot")]
    Copilot,
    /// Aider AI pair programming CLI (`aider`).
    #[serde(alias = "aider-chat")]
    Aider,
    /// Cline autonomous coding CLI (`cline`).
    #[serde(alias = "cline-cli")]
    Cline,
    /// Block Goose AI agent CLI (`goose`).
    #[serde(alias = "goose-cli", alias = "block-goose")]
    Goose,
    /// Mistral Vibe coding CLI (`vibe`).
    #[serde(alias = "mistral", alias = "mistral-vibe")]
    Vibe,
    /// Roo Code CLI (`roo`).
    #[serde(alias = "roo-code", alias = "roocode")]
    Roo,
    /// Kilo Code CLI (`kilocode`).
    #[serde(alias = "kilocode", alias = "kilo-code")]
    Kilo,
}

const CODEX_PRESETS: &[ModelPreset] = &[ModelPreset {
    id: "gpt-6.2-sol",
    detail: "example from Codex CLI docs",
}];

const ANTIGRAVITY_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "gemini-4-hydrogen-medium",
        detail: "example from Antigravity CLI docs",
    },
    ModelPreset {
        id: "gemini-4-argon-high",
        detail: "Gemini Argon (High) · Antigravity CLI",
    },
    ModelPreset {
        id: "gemini-3.8-flash-high",
        detail: "Gemini 3.8 Flash (High) · Antigravity CLI",
    },
    ModelPreset {
        id: "gemini-3.6-flash-medium",
        detail: "Gemini 3.6 Flash (Medium) · Antigravity CLI",
    },
];

const OPENCODE_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "anthropic/claude-sonnet-5-5",
        detail: "example from OpenCode docs",
    },
    ModelPreset {
        id: "openai/gpt-6.1-sol",
        detail: "example from OpenCode docs",
    },
];

const CLAUDE_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "sonnet",
        detail: "Claude Sonnet · balanced default",
    },
    ModelPreset {
        id: "opus",
        detail: "Claude Opus · complex reasoning",
    },
    ModelPreset {
        id: "haiku",
        detail: "Claude Haiku · fast lightweight tasks",
    },
];

const WORKBUDDY_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "deepseek-v3",
        detail: "DeepSeek V3 · WorkBuddy / CodeBuddy",
    },
    ModelPreset {
        id: "deepseek-r1",
        detail: "DeepSeek R1 · reasoning",
    },
    ModelPreset {
        id: "glm-4.7",
        detail: "GLM 4.7 · WorkBuddy",
    },
];

const ZCODE_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "glm-5.4",
        detail: "GLM-5.4 · latest flagship Z.ai / Zhipu model",
    },
    ModelPreset {
        id: "glm-5.2",
        detail: "GLM-5.2 · balanced coding model",
    },
    ModelPreset {
        id: "glm-4.7",
        detail: "GLM-4.7 · fast coding model",
    },
];

const KIMI_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "kimi-k2.5",
        detail: "Kimi K2.5 · flagship Moonshot coding model",
    },
    ModelPreset {
        id: "kimi-k2-thinking",
        detail: "Kimi K2 Thinking · deep reasoning",
    },
    ModelPreset {
        id: "kimi-for-coding",
        detail: "Kimi for Coding · coding-optimized default",
    },
];

const QWEN_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "qwen3-coder-plus",
        detail: "Qwen3 Coder Plus · flagship coding model",
    },
    ModelPreset {
        id: "qwen3-coder-flash",
        detail: "Qwen3 Coder Flash · fast lightweight coding",
    },
    ModelPreset {
        id: "qwen3-max",
        detail: "Qwen3 Max · complex reasoning & architecture",
    },
];

const COPILOT_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "claude-sonnet-4.5",
        detail: "Claude Sonnet 4.5 · via GitHub Copilot",
    },
    ModelPreset {
        id: "gpt-5",
        detail: "GPT-5 · via GitHub Copilot",
    },
    ModelPreset {
        id: "gemini-2.5-pro",
        detail: "Gemini 2.5 Pro · via GitHub Copilot",
    },
];

const AIDER_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "anthropic/claude-sonnet-4-6",
        detail: "Claude Sonnet 4.6 · via Aider",
    },
    ModelPreset {
        id: "openai/gpt-5",
        detail: "GPT-5 · via Aider",
    },
    ModelPreset {
        id: "deepseek/deepseek-chat",
        detail: "DeepSeek Chat · via Aider",
    },
];

const CLINE_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "anthropic/claude-sonnet-4-6",
        detail: "Claude Sonnet 4.6 · via Cline",
    },
    ModelPreset {
        id: "openai/gpt-5",
        detail: "GPT-5 · via Cline",
    },
    ModelPreset {
        id: "google/gemini-2.5-pro",
        detail: "Gemini 2.5 Pro · via Cline",
    },
];

const GOOSE_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "claude-sonnet-4-6",
        detail: "Claude Sonnet 4.6 · via Goose",
    },
    ModelPreset {
        id: "gpt-5",
        detail: "GPT-5 · via Goose",
    },
    ModelPreset {
        id: "gemini-2.5-pro",
        detail: "Gemini 2.5 Pro · via Goose",
    },
];

const VIBE_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "devstral-2",
        detail: "Devstral 2 · flagship Mistral coding model",
    },
    ModelPreset {
        id: "devstral-small-2",
        detail: "Devstral Small 2 · fast coding model",
    },
    ModelPreset {
        id: "mistral-large-latest",
        detail: "Mistral Large · general reasoning",
    },
];

const ROO_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "anthropic/claude-sonnet-4-6",
        detail: "Claude Sonnet 4.6 · via Roo Code",
    },
    ModelPreset {
        id: "openai/gpt-5",
        detail: "GPT-5 · via Roo Code",
    },
    ModelPreset {
        id: "google/gemini-2.5-pro",
        detail: "Gemini 2.5 Pro · via Roo Code",
    },
];

const KILO_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "anthropic/claude-sonnet-4.6",
        detail: "Claude Sonnet 4.6 · via Kilo Code",
    },
    ModelPreset {
        id: "openai/gpt-5.4-mini",
        detail: "GPT-5.4 Mini · via Kilo Code",
    },
    ModelPreset {
        id: "google/gemini-2.5-pro",
        detail: "Gemini 2.5 Pro · via Kilo Code",
    },
];

pub const PROVIDER_REGISTRY: [ProviderMeta; 15] = [
    ProviderMeta {
        id: ProviderId::Codex,
        as_str: "codex",
        default_program: "codex",
        title: "Codex",
        package: "@openai/codex",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @openai/codex",
        login_hint: "run `codex login` in your terminal",
        color_rgb: (34, 211, 238),
        model_hint: "See all models available for your account with /model inside Codex CLI.",
        manual_model_detail: "exact model ID from `codex`",
        presets: CODEX_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Antigravity,
        as_str: "antigravity",
        default_program: "agy",
        title: "Antigravity",
        package: "antigravity.google/cli",
        install_kind: InstallKind::OfficialScript,
        install_command: "https://antigravity.google/cli",
        login_hint: "run `agy login` and sign in with your Google account",
        color_rgb: (167, 139, 250),
        model_hint: "Options from Antigravity CLI docs. Availability depends on your account.",
        manual_model_detail: "e.g. model slug from `agy` (see list in /model)",
        presets: ANTIGRAVITY_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Opencode,
        as_str: "opencode",
        default_program: "opencode",
        title: "OpenCode",
        package: "@opencode/cli",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @opencode/cli",
        login_hint: "run `opencode auth login`",
        color_rgb: (251, 191, 36),
        model_hint: "Format: provider/model. Connected providers and models: /models in OpenCode.",
        manual_model_detail: "provider/model format (e.g. anthropic/claude-sonnet-5-5)",
        presets: OPENCODE_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Claude,
        as_str: "claude",
        default_program: "claude",
        title: "Claude Code",
        package: "@anthropic-ai/claude-code",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @anthropic-ai/claude-code",
        login_hint: "run `claude login` and sign in with your Anthropic account",
        color_rgb: (52, 211, 153),
        model_hint: "Aliases (sonnet, opus, haiku) or full model IDs supported by Claude Code CLI.",
        manual_model_detail: "exact model ID or alias from `claude` (e.g. sonnet)",
        presets: CLAUDE_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Workbuddy,
        as_str: "workbuddy",
        default_program: "codebuddy",
        title: "WorkBuddy",
        package: "@tencent-ai/codebuddy-code",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @tencent-ai/codebuddy-code",
        login_hint: "run `codebuddy login` in your terminal",
        color_rgb: (96, 165, 250),
        model_hint: "Model IDs supported by WorkBuddy / CodeBuddy Code CLI (`codebuddy --model`).",
        manual_model_detail: "exact model ID from `codebuddy` (e.g. deepseek-v3)",
        presets: WORKBUDDY_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Zcode,
        as_str: "zcode",
        default_program: "zcode",
        title: "ZCode (GLM)",
        package: "zcode-app-cli",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g zcode-app-cli",
        login_hint: "configure `zcode` or set ZAI_API_KEY / BIGMODEL_API_KEY",
        color_rgb: (56, 189, 248),
        model_hint: "GLM model IDs supported by ZCode CLI (`zcode --model`, e.g. glm-5.4, glm-4.7).",
        manual_model_detail: "GLM model ID from `zcode` (e.g. glm-5.4)",
        presets: ZCODE_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Kimi,
        as_str: "kimi",
        default_program: "kimi",
        title: "Kimi Code",
        package: "@moonshot-ai/kimi-code",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @moonshot-ai/kimi-code",
        login_hint: "run `kimi login` and sign in with your Moonshot account",
        color_rgb: (244, 114, 182),
        model_hint: "Model IDs supported by Kimi Code CLI (`kimi --model`, e.g. kimi-k2.5).",
        manual_model_detail: "Kimi model ID from `kimi` (e.g. kimi-k2.5)",
        presets: KIMI_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Qwen,
        as_str: "qwen",
        default_program: "qwen",
        title: "Qwen Code",
        package: "@qwen-code/qwen-code",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @qwen-code/qwen-code",
        login_hint: "run `qwen` to sign in or set DASHSCOPE_API_KEY / OPENAI_API_KEY",
        color_rgb: (129, 140, 248),
        model_hint: "Model IDs supported by Qwen Code CLI (`qwen --model`, e.g. qwen3-coder-plus).",
        manual_model_detail: "Qwen model ID from `qwen` (e.g. qwen3-coder-plus)",
        presets: QWEN_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Copilot,
        as_str: "copilot",
        default_program: "copilot",
        title: "GitHub Copilot",
        package: "@github/copilot",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @github/copilot",
        login_hint: "run `copilot login` (or `gh auth login`) with your GitHub account",
        color_rgb: (192, 132, 252),
        model_hint: "Model IDs supported by GitHub Copilot CLI (`copilot --model`, e.g. claude-sonnet-4.5, gpt-5).",
        manual_model_detail: "model ID from `copilot` (e.g. claude-sonnet-4.5, gpt-5)",
        presets: COPILOT_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Aider,
        as_str: "aider",
        default_program: "aider",
        title: "Aider",
        package: "aider-chat",
        install_kind: InstallKind::PipUv,
        install_command: "uv tool install aider-chat",
        login_hint: "set OPENAI_API_KEY, ANTHROPIC_API_KEY, or provider key for `aider`",
        color_rgb: (74, 222, 128),
        model_hint: "Model IDs supported by Aider (`aider --model`, e.g. anthropic/claude-sonnet-4-6, deepseek/deepseek-chat).",
        manual_model_detail: "provider/model ID for `aider` (e.g. anthropic/claude-sonnet-4-6)",
        presets: AIDER_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Cline,
        as_str: "cline",
        default_program: "cline",
        title: "Cline",
        package: "cline",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g cline",
        login_hint: "run `cline auth` or set your provider API key",
        color_rgb: (45, 212, 191),
        model_hint: "Model IDs supported by Cline CLI (`cline -m`, e.g. anthropic/claude-sonnet-4-6, openai/gpt-5).",
        manual_model_detail: "model ID for `cline` (e.g. anthropic/claude-sonnet-4-6)",
        presets: CLINE_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Goose,
        as_str: "goose",
        default_program: "goose",
        title: "Goose",
        package: "block/goose",
        install_kind: InstallKind::Manual,
        install_command: "https://block.github.io/goose/docs/getting-started/installation",
        login_hint: "run `goose configure` to set up your provider and API key",
        color_rgb: (251, 146, 60),
        model_hint: "Model IDs supported by Goose CLI (`goose run --model`, configured via `goose configure`).",
        manual_model_detail: "model ID for `goose` (e.g. claude-sonnet-4-6, gpt-5)",
        presets: GOOSE_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Vibe,
        as_str: "vibe",
        default_program: "vibe",
        title: "Mistral Vibe",
        package: "mistral-vibe",
        install_kind: InstallKind::PipUv,
        install_command: "uv tool install mistral-vibe",
        login_hint: "run `vibe` to configure or set MISTRAL_API_KEY",
        color_rgb: (249, 115, 22),
        model_hint: "Model IDs supported by Mistral Vibe CLI (`vibe --model`, e.g. devstral-2).",
        manual_model_detail: "Mistral model ID for `vibe` (e.g. devstral-2, mistral-large-latest)",
        presets: VIBE_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Roo,
        as_str: "roo",
        default_program: "roo",
        title: "Roo Code",
        package: "@quantum-ai/roo-code-cli",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @quantum-ai/roo-code-cli",
        login_hint: "configure `roo` or set your provider API key",
        color_rgb: (168, 85, 247),
        model_hint: "Model IDs supported by Roo Code CLI (`roo --model`, e.g. anthropic/claude-sonnet-4-6).",
        manual_model_detail: "model ID for `roo` (e.g. anthropic/claude-sonnet-4-6, openai/gpt-5)",
        presets: ROO_PRESETS,
    },
    ProviderMeta {
        id: ProviderId::Kilo,
        as_str: "kilo",
        default_program: "kilocode",
        title: "Kilo Code",
        package: "@kilocode/cli",
        install_kind: InstallKind::Npm,
        install_command: "npm install -g @kilocode/cli",
        login_hint: "run `kilocode auth` and sign in with your Kilo Code account",
        color_rgb: (250, 204, 21),
        model_hint: "Model IDs supported by Kilo Code CLI (`kilocode run --model`, e.g. anthropic/claude-sonnet-4.6).",
        manual_model_detail: "provider/model ID for `kilocode` (e.g. anthropic/claude-sonnet-4.6)",
        presets: KILO_PRESETS,
    },
];

impl ProviderId {
    pub const ALL: [ProviderId; 15] = [
        ProviderId::Codex,
        ProviderId::Antigravity,
        ProviderId::Opencode,
        ProviderId::Claude,
        ProviderId::Workbuddy,
        ProviderId::Zcode,
        ProviderId::Kimi,
        ProviderId::Qwen,
        ProviderId::Copilot,
        ProviderId::Aider,
        ProviderId::Cline,
        ProviderId::Goose,
        ProviderId::Vibe,
        ProviderId::Roo,
        ProviderId::Kilo,
    ];

    /// Metadata descriptor for this provider (single source of truth).
    pub fn meta(self) -> &'static ProviderMeta {
        &PROVIDER_REGISTRY[self as usize]
    }

    /// Default command name and string representation in configs.
    pub fn as_str(self) -> &'static str {
        self.meta().as_str
    }

    /// Command searched in PATH if `binary` is not specified in config.
    pub fn default_program(self) -> &'static str {
        self.meta().default_program
    }

    /// Display name for the UI.
    pub fn title(self) -> &'static str {
        self.meta().title
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProviderId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "codex" => Ok(ProviderId::Codex),
            "antigravity" | "agy" | "gemini" => Ok(ProviderId::Antigravity),
            "opencode" | "open-code" => Ok(ProviderId::Opencode),
            "claude" | "claude-code" => Ok(ProviderId::Claude),
            "workbuddy" | "workbuddy-ai" | "codebuddy" | "codebuddy-code" => {
                Ok(ProviderId::Workbuddy)
            }
            "zcode" | "glm" | "z-code" | "zai" => Ok(ProviderId::Zcode),
            "kimi" | "kimi-code" | "kimi-cli" | "moonshot" => Ok(ProviderId::Kimi),
            "qwen" | "qwen-code" | "qwen-cli" => Ok(ProviderId::Qwen),
            "copilot" | "github-copilot" | "gh-copilot" => Ok(ProviderId::Copilot),
            "aider" | "aider-chat" => Ok(ProviderId::Aider),
            "cline" | "cline-cli" => Ok(ProviderId::Cline),
            "goose" | "goose-cli" | "block-goose" => Ok(ProviderId::Goose),
            "vibe" | "mistral" | "mistral-vibe" => Ok(ProviderId::Vibe),
            "roo" | "roo-code" | "roocode" => Ok(ProviderId::Roo),
            "kilo" | "kilocode" | "kilo-code" => Ok(ProviderId::Kilo),
            other => Err(format!(
                "unknown agent '{other}' (expected codex, antigravity, opencode, claude, workbuddy, zcode, kimi, qwen, copilot, aider, cline, goose, vibe, roo, or kilo)"
            )),
        }
    }
}

/// Agent access mode for the project.
///
/// Levels are intentionally simple and explicit: read-only, workspace writes,
/// and full access. The adapter selects the specific flags for each CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessMode {
    /// Read-only: agent inspects the project without modifying files.
    ReadOnly,
    /// Workspace write: agent can edit project files without unrestricted
    /// system access.
    WorkspaceWrite,
    /// Full access: agent can run commands without confirmation.
    FullAccess,
}

impl AccessMode {
    pub const ALL: [AccessMode; 3] = [
        AccessMode::ReadOnly,
        AccessMode::WorkspaceWrite,
        AccessMode::FullAccess,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "read-only",
            AccessMode::WorkspaceWrite => "workspace-write",
            AccessMode::FullAccess => "full-access",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "read-only",
            AccessMode::WorkspaceWrite => "workspace-write",
            AccessMode::FullAccess => "full-access",
        }
    }

    /// Short explanation shown to the user before a run.
    pub fn description(self) -> &'static str {
        match self {
            AccessMode::ReadOnly => "agent inspects the project and should not modify files",
            AccessMode::WorkspaceWrite => {
                "agent can modify project files; other commands follow CLI rules"
            }
            AccessMode::FullAccess => {
                "agent can modify files and run commands without confirmation — use with care"
            }
        }
    }
}

impl fmt::Display for AccessMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AccessMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read-only" | "readonly" | "read" => Ok(AccessMode::ReadOnly),
            "workspace-write" | "workspace" | "write" => Ok(AccessMode::WorkspaceWrite),
            "full-access" | "full" | "danger-full-access" => Ok(AccessMode::FullAccess),
            other => Err(format!(
                "unknown access mode '{other}' (expected read-only, workspace-write, or full-access)"
            )),
        }
    }
}

/// Strategy for merging results from isolated worktrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    /// Automatically merge step branches into the current project branch.
    Auto,
    /// Keep step branches for manual merge or cherry-pick.
    Manual,
    /// Do not merge or keep step changes (report and logs only).
    None,
}

impl MergeStrategy {
    pub const ALL: [MergeStrategy; 3] = [
        MergeStrategy::Auto,
        MergeStrategy::Manual,
        MergeStrategy::None,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MergeStrategy::Auto => "auto",
            MergeStrategy::Manual => "manual",
            MergeStrategy::None => "none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MergeStrategy::Auto => "auto",
            MergeStrategy::Manual => "manual",
            MergeStrategy::None => "none",
        }
    }
}

impl fmt::Display for MergeStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MergeStrategy {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(MergeStrategy::Auto),
            "manual" => Ok(MergeStrategy::Manual),
            "none" | "off" => Ok(MergeStrategy::None),
            other => Err(format!(
                "unknown merge strategy '{other}' (expected auto, manual, or none)"
            )),
        }
    }
}

/// Merge outcome for a single step or an entire run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStatus {
    /// Step branch was merged into the project.
    Merged,
    /// Branch was kept; the user performs the merge.
    Manual,
    /// Merge was skipped (`none` strategy or incomplete step).
    Skipped,
    /// Merge conflict occurred; branch was kept and merge was aborted.
    Conflict,
    /// Merge failed due to a technical error.
    Failed,
}

impl MergeStatus {
    pub fn label(self) -> &'static str {
        match self {
            MergeStatus::Merged => "merged",
            MergeStatus::Manual => "manual",
            MergeStatus::Skipped => "skipped",
            MergeStatus::Conflict => "conflict",
            MergeStatus::Failed => "error",
        }
    }

    /// A merge conflict or error marks the run as failed.
    pub fn is_success(self) -> bool {
        matches!(
            self,
            MergeStatus::Merged | MergeStatus::Manual | MergeStatus::Skipped
        )
    }
}

/// Run type: single agent or a chain of roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Single,
    Team,
}

impl RunKind {
    pub fn label(self) -> &'static str {
        match self {
            RunKind::Single => "single",
            RunKind::Team => "team",
        }
    }
}

/// Status of a run or step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Step is scheduled but has not started yet.
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn label(self) -> &'static str {
        match self {
            RunStatus::Pending => "pending",
            RunStatus::Running => "running",
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
        }
    }

    pub fn is_success(self) -> bool {
        matches!(self, RunStatus::Succeeded)
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        )
    }
}

/// Common failure category inferred from error text.
///
/// This is only a hint for the user: VYNX does not know exact quotas and does
/// not attempt to bypass provider limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Quota,
    Auth,
    CommandNotFound,
    Timeout,
    /// CLI exited successfully, but its output could not be parsed as the
    /// expected structured response (malformed JSON, missing final field).
    InvalidResponse,
    Other,
}

impl FailureKind {
    pub fn label(self) -> &'static str {
        match self {
            FailureKind::Quota => "quota",
            FailureKind::Auth => "auth",
            FailureKind::CommandNotFound => "missing CLI",
            FailureKind::Timeout => "timeout",
            FailureKind::InvalidResponse => "invalid output",
            FailureKind::Other => "error",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_registry_matches_enum_order_and_roundtrips() {
        assert_eq!(PROVIDER_REGISTRY.len(), ProviderId::ALL.len());
        for provider in ProviderId::ALL {
            let meta = provider.meta();
            assert_eq!(meta.id, provider);
            assert!(!meta.package.is_empty());
            assert!(!meta.install_command.is_empty());
            let json = serde_json::to_string(&provider).unwrap();
            assert_eq!(json, format!("\"{}\"", provider.as_str()));
            let parsed: ProviderId = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, provider);
            assert_eq!(provider.as_str().parse::<ProviderId>().unwrap(), provider);
        }
    }

    #[test]
    fn provider_id_roundtrip() {
        for provider in ProviderId::ALL {
            let json = serde_json::to_string(&provider).unwrap();
            assert_eq!(json, format!("\"{}\"", provider.as_str()));
            let parsed: ProviderId = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, provider);
            assert_eq!(provider.as_str().parse::<ProviderId>().unwrap(), provider);
        }
    }

    #[test]
    fn provider_id_accepts_legacy_gemini_and_agy_aliases() {
        for alias in ["gemini", "agy", "antigravity", "Antigravity"] {
            assert_eq!(
                alias.parse::<ProviderId>().unwrap(),
                ProviderId::Antigravity
            );
        }
        for alias in ["\"gemini\"", "\"agy\""] {
            let parsed: ProviderId = serde_json::from_str(alias).unwrap();
            assert_eq!(parsed, ProviderId::Antigravity);
        }
        let map: std::collections::BTreeMap<ProviderId, u32> =
            serde_json::from_str(r#"{"gemini": 1}"#).unwrap();
        assert_eq!(map[&ProviderId::Antigravity], 1);
        assert_eq!(ProviderId::Antigravity.default_program(), "agy");
        assert_eq!(ProviderId::Antigravity.title(), "Antigravity");
    }

    #[test]
    fn access_mode_roundtrip_and_aliases() {
        for mode in AccessMode::ALL {
            assert_eq!(mode.as_str().parse::<AccessMode>().unwrap(), mode);
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{}\"", mode.as_str()));
            let parsed: AccessMode = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, mode);
        }
        assert_eq!(
            "write".parse::<AccessMode>().unwrap(),
            AccessMode::WorkspaceWrite
        );
        assert_eq!(
            "full".parse::<AccessMode>().unwrap(),
            AccessMode::FullAccess
        );
        assert!("unknown".parse::<AccessMode>().is_err());
    }
}
