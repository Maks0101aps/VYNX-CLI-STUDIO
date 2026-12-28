# Changelog

All notable changes to VYNX are documented in this file.

## [0.5.4.2] - 2026-12-28

### Added
- **Solo AI Chat & Live Model Preset Picker**:
  - Added an **Active AI header bar** in Chat showing the active provider, ready status, current model tag (`model: auto` or selected model), and a one-click **`Solo mode`** toggle to hide the Team/Details pane for distraction-free 1-on-1 chat.
  - Added clickable **model preset chips** directly above the Chat composer populated dynamically from the selected AI provider's `PROVIDER_REGISTRY` presets, plus one-click **`auto`** reset.
- **Native Folder Picker in Switch Project**: added **`Browse…`** button (PowerShell `FolderBrowserDialog` on Windows with `CREATE_NO_WINDOW`, `osascript` on macOS, `zenity`/`kdialog` on Linux), automatic quote stripping when pasting paths, and inline validation feedback.
- **Lightweight VYNX App Icon**: added crisp 4 KB `icon.png` (window icon) and 22 KB multi-size `vynx.ico` (embedded in `vynx-studio.exe` via `rc.exe` with zero new crates, and wired into `installer/vynx.iss`).

### Fixed
- **Windows console window hidden in release builds**: enabled `windows_subsystem = "windows"` in `vynx-studio/src/main.rs` so launching Studio no longer leaves a black CMD window open.
- **Windows CI parallel test collision**: gave the Studio Constructor test its own unique temporary directory.

## [0.5.4.1] - 2026-12-27

### Added
- **Studio Constructor (`Studio Constructor` tab, `vynx-core::studio_config`)**:
  - Build VYNX Studio like a modular constructor — toggle optional workspace modules on/off (`Built-in Code Editor`, `Agent Team`, `Task History`, `Token Usage`, `Access Check`, `Live Details Pane`) with one-click presets (`Minimal AI`, `AI Studio (Default)`, `Full IDE + Code`), persisted automatically in `~/.vynx/studio.json`.
  - **Built-in Code Editor is OFF by default**: fresh installs stay clean and AI-first (just like CLI providers are opt-in); users who want manual code editing enable it with one switch in the Studio Constructor.
- **Daylight Paper Light Theme + Obsidian Dark Theme**:
  - Full semantic design token system across every Studio component (`Theme.light` + native Slint `ColorScheme` sync).
  - Instant one-click Sun/Moon toggle in the top bar and visual Dark/Light preview cards in the Studio Constructor.

## [0.5.4] - 2026-12-27

### Added
- **Built-in Lightweight Code Editor in VYNX Studio (`Code` tab, `vynx-core::editor`)**:
  - Supports **23 languages** (`Rust`, `TypeScript`, `JavaScript`, `Python`, `Go`, `C`, `C++`, `C#`, `Java`, `Kotlin`, `Swift`, `PHP`, `Ruby`, `HTML`, `CSS`, `JSON`, `TOML`, `YAML`, `Markdown`, `SQL`, `Shell`, `Slint`, `Text`) with **zero extra crates**.
  - Project file explorer with instant filename filter, safe path-traversal-guarded open/save/create, dirty indicator (`*`), and one-click **Ask Agent** handoff to Chat.
  - **Live Smart Completions bar**: ranks open-document symbols (`sym`) and language keywords (`kw`) in real time with click-to-insert chips.
- **External LSP Bridge (`vynx-agents::lsp`)**: detects installed external Language Servers (`rust-analyzer`, `typescript-language-server`, `pyright-langserver`, `gopls`, `clangd`, `slint-lsp`, etc.) via `PATH` and includes standard JSON-RPC 2.0 `Content-Length` framing without bundling heavy binaries.

## [0.5.3.3] - 2026-12-27

### Added
- **Lightweight Windows Setup (`installer/vynx.iss`)**: modern Inno Setup 6 installer (`lzma2/ultra64` solid compression, per-user non-admin install into `%LOCALAPPDATA%\VYNX`, automatic user `PATH` registration & clean uninstall, optional Desktop shortcut) integrated into `.github/workflows/release.yml`.
- **Lightweight macOS/Linux installer (`installer/install.sh`)**: zero-dependency shell installer that fetches the latest GitHub Release into `~/.vynx/bin`.

### Changed
- **Release binary size optimization (`Cargo.toml`)**: switched `[profile.release]` to `opt-level = "z"`, full `lto = true`, `codegen-units = 1`, `panic = "abort"`, and `strip = true` per official Rust size-optimization guidance.

## [0.5.3.2] - 2026-12-27

### Added
- **Connectors system (`vynx-core::connectors` + `vynx connectors list|add|remove|check`)**: configure external service integrations (`github`, `linear`, `slack`, `jira`, `notion`, `postgres`, `webhook`, `custom`) in `$VYNX_HOME/connectors.json` and `.vynx/connectors.json` storing environment variable *names* only (zero raw secrets), with readiness checks via `vynx connectors check`.

## [0.5.3.1] - 2026-12-27

### Added
- **Skills system (`vynx-core::skills` + `vynx skills list|add|show|remove`)**: discovers `SKILL.md` files in `$VYNX_HOME/skills/<name>/SKILL.md` (global) and `.vynx/skills/<name>/SKILL.md` (project), parses YAML frontmatter (`name`, `description`) and markdown instructions, and supports creating, inspecting, and removing skills.

## [0.5.3] - 2026-12-27

### Added
- **MCP (Model Context Protocol) support** (`vynx-core::mcp` + `vynx mcp list|add|remove|enable|disable|export`): manage stdio & HTTP MCP servers in `$VYNX_HOME/mcp.json` and `.vynx/mcp.json` (storing env variable names only, never raw secrets) and export standard `{"mcpServers": ...}` JSON.
- **GitHub Releases Auto-Update (CLI, TUI & VYNX Studio)** (`vynx-agents::update` + `vynx update [--download] [--json]`): automatic background check on startup in TUI and Studio (opt-out via `VYNX_NO_UPDATE_CHECK=1`), showing a live update notification banner in Studio with a one-click **Download update** button that saves the matching platform release into `$VYNX_HOME/updates/<tag>/`.

## [0.5.2] - 2026-12-27

### Added
- **Built-in Team Presets** (`TEAM_PRESETS` in `vynx-core/src/roles.rs`): one-click team pipelines in VYNX Studio (**Default**, **Fast**, **Multi-vendor**, **Open-source**).
- **Model Preset Cycling in VYNX Studio**: added a **preset** button on every provider row in Models & Roles to cycle through curated models from `ProviderMeta::presets` and back to `auto`.
- **Installed-Only Sidebar Filter in VYNX Studio**: added a **Ready / All** toggle in the `CLI Agents` sidebar header to hide unavailable CLIs when working with a subset of the 15 providers.

## [0.5.1] - 2026-12-27

### Added
- **Unified `ProviderMeta` registry** (`crates/vynx-core/src/model.rs`): single source of truth for all 15 providers (`title`, `as_str`, `default_program`, `package`, `InstallKind`, `install_command`, `login_hint`, `color_rgb`, `model_hint`, `manual_model_detail`, and curated `ModelPreset` lists).
- **Dynamic Models & Roles UI in VYNX Studio**: replaced 15 hardcoded `model-*` Slint properties with a single dynamic `model-rows` model, added a provider filter field (`Filter providers…`), and per-provider `auto` reset button.
- **Smart Install UX**: `AgentCard` now exposes `install-kind`, `install-command`, and `auto-installable`. Non-npm/non-script CLIs (`aider`, `vibe`, `goose`) display their exact install command instead of attempting an npm install.

### Changed
- Synchronized `Cargo.toml` workspace version to `0.5.1` and restored `VYNX_VERSION = env!("CARGO_PKG_VERSION")`.
- Removed duplicated provider `match` blocks across `install.rs`, `tui/app.rs`, `tui/theme.rs`, `tui/ui.rs`, `app-window.slint`, and `vynx-studio/src/lib.rs`.
- Updated `README.md` with the complete 15-provider table, install methods, and aliases.
- Removed stale Cursor Agent entry from `CHANGELOG.md` (replaced by Roo Code & Kilo Code).

## [0.5.0.1.10] - 2026-12-27

### Added
- **Kilo Code CLI provider (`kilo` / `kilocode`)**: added `ProviderId::Kilo` (with `kilocode`, `kilo-code` aliases), `KiloAdapter` (`kilocode run --json`, `--mode ask | code`, `--auto`, `--model`, `-- <task>`), NDJSON event/usage/cost parser, npm installer metadata (`@kilocode/cli`), TUI presets, Studio UI integration, and end-to-end tests.

## [0.5.0.1.9] - 2026-12-27

### Added
- **Roo Code CLI provider (`roo`)**: added `ProviderId::Roo` (with `roo-code`, `roocode` aliases), `RooAdapter` (`--print --json`, `--mode architect | code`, `--yolo`, `--model`, `--prompt`), JSON result/usage/cost parser, npm installer metadata (`@quantum-ai/roo-code-cli`), TUI presets, Studio UI integration, and end-to-end tests.

## [0.5.0.1.8] - 2026-12-27

### Added
- **Mistral Vibe CLI provider (`vibe`)**: added `ProviderId::Vibe` (with `mistral`, `mistral-vibe` aliases), `VibeAdapter` (`--output json`, `--agent plan | accept-edits` / `--auto-approve`, `--model`, `--prompt`), JSON response/usage parser, TUI presets (`devstral-2`, `devstral-small-2`, `mistral-large-latest`), Studio UI integration, and end-to-end tests.

## [0.5.0.1.7] - 2026-12-27

### Added
- **Goose CLI provider (`goose`)**: added `ProviderId::Goose` (with `goose-cli`, `block-goose` aliases), `GooseAdapter` (`goose run --no-session --output-format json --text`, `GOOSE_MODE=chat|smart_approve|auto`), JSON `messages` & `usage` parser, TUI presets, Studio UI integration, and end-to-end tests.

## [0.5.0.1.6] - 2026-12-27

### Added
- **Cline CLI provider (`cline`)**: added `ProviderId::Cline` (with `cline-cli` alias), `ClineAdapter` (`--json`, `-p` / `--yolo`, `-m`, `-- <task>`), NDJSON event/usage/cost parser, npm installer metadata (`cline`), TUI presets, Studio UI integration, and end-to-end tests.

## [0.5.0.1.5] - 2026-12-27

### Added
- **Aider CLI provider (`aider`)**: added `ProviderId::Aider` (with `aider-chat` alias), `AiderAdapter` (`--no-auto-commits`, `--no-pretty`, `--chat-mode ask | code`, `--yes-always`, `--model`, `--message`), plain-text & optional JSON parser, TUI presets (`anthropic/claude-sonnet-4-6`, `openai/gpt-5`, `deepseek/deepseek-chat`), Studio UI integration, and end-to-end tests.

## [0.5.0.1.4] - 2026-12-27

### Added
- **GitHub Copilot CLI provider (`copilot`)**: added `ProviderId::Copilot` (with `github-copilot`, `gh-copilot` aliases), `CopilotAdapter` (`--output-format json`, `--deny-tool write --deny-tool shell` / `--allow-tool write` / `--allow-all`, `--model`, `-p`), JSON response/usage parser, npm installer metadata (`@github/copilot`), TUI presets (`claude-sonnet-4.5`, `gpt-5`, `gemini-2.5-pro`), Studio UI integration, and end-to-end tests.

## [0.5.0.1.3] - 2026-12-27

### Added
- **Qwen Code CLI provider (`qwen`)**: added `ProviderId::Qwen` (with `qwen-code`, `qwen-cli` aliases), `QwenAdapter` (`--output-format json`, `--approval-mode plan | auto-edit`, `--yolo`, `--model`, `-p`), JSON response & `stats.models.*.tokens` parser, npm installer metadata (`@qwen-code/qwen-code`), TUI presets (`qwen3-coder-plus`, `qwen3-coder-flash`, `qwen3-max`), Studio UI integration, and end-to-end tests.

## [0.5.0.1.2] - 2026-12-27

### Added
- **Kimi Code CLI provider (`kimi`)**: added `ProviderId::Kimi` (with `kimi-code`, `kimi-cli`, `moonshot` aliases), `KimiAdapter` (`--print`, `--output-format stream-json`, `--plan` / `--yolo`, `--model`, `--prompt`), streaming JSONL parser with tool/text/usage events, npm installer metadata (`@moonshot-ai/kimi-code`), TUI presets (`kimi-k2.5`, `kimi-k2-thinking`, `kimi-for-coding`), Studio UI integration, and end-to-end tests.

## [0.5.0.1.1] - 2026-12-27

### Added
- **ZCode (GLM) CLI provider (`zcode`)**: added `ProviderId::Zcode` (with `glm`, `z-code`, `zai` aliases), `ZcodeAdapter` (`--json`, `--mode plan | auto-edit | yolo`, `--model`, `--prompt`), JSON response/usage parser, npm installer metadata (`zcode-app-cli`), TUI GLM presets (`glm-5.4`, `glm-5.2`, `glm-4.7`), Studio UI integration, and end-to-end tests.

## [0.5.0.1] - 2026-12-27

### Added
- **WorkBuddy AI CLI provider (`workbuddy` / `codebuddy`)**: added `ProviderId::Workbuddy` (with `codebuddy`, `codebuddy-code`, `workbuddy-ai` aliases), `WorkbuddyAdapter` (`--output-format json`, `--permission-mode plan | acceptEdits`, `--dangerously-skip-permissions`), JSON result/usage/cost parser, npm installer metadata (`@tencent-ai/codebuddy-code`), TUI presets, Studio UI integration, and end-to-end tests.
- **Scalable multi-provider UI & probing**: refactored CLI `probe_all` to run concurrently over `ProviderId::ALL`, made VYNX Studio's sidebar agent list, Composer dropdown, and Models & Roles provider fields scrollable and dynamic.

## [0.5.0] - 2026-12-26

### Added
- **Multi-turn chat context**: TUI and VYNX Studio automatically include prior conversation turns (within the context budget) in follow-up prompts, plus `vynx run --continue <RUN_ID>` in the CLI.
- **Claude Code CLI provider (`claude`)**: added `ProviderId::Claude`, `ClaudeAdapter` (`--output-format json`, `--permission-mode plan | acceptEdits`, `--dangerously-skip-permissions`), JSON result/usage/cost parser, npm installer metadata (`@anthropic-ai/claude-code`), TUI presets, and Studio UI integration.
- **VYNX Studio Team Builder & Session Model Override**: edit team pipeline steps (cycle agent, cycle access, add/remove steps) directly in Models & Roles and override the chat session model from the Chat screen.
- **VYNX Studio History Parity**: filter runs by status (`All`, `Succeeded`, `Failed`, `Cancelled`), search by task/ID, toggle inline step diffs, export selected runs to `.vynx/exports/<run-id>.md`, and delete runs via `Controller`.
- **Release automation**: added `.github/workflows/release.yml` to build Windows, Linux, and macOS release archives with `SHA256SUMS` on `v*` tags.

## [0.4.5] - 2026-12-26
- Added `RunStore::prune(keep)` and `vynx history prune --keep <N> [--json]`.
- Added `Command::DeleteRun` / `AppEvent::RunDeleted` in `vynx-app::Controller` and the **Delete** button in VYNX Studio Run History.

## [0.4.4] - 2026-12-26
- Added `vynx history --status <STATUS> --search <TEXT>` filtering.
- Added `vynx history export <ID> [--output <FILE>]` Markdown export.

## [0.4.3] - 2026-12-26
- Added `RunStore::delete` with strict run-ID validation and `vynx history delete <ID> [--json]`.
- Added **Show diff / Hide diff** toggle in VYNX Studio Run History.

## [0.4.2] - 2026-12-26
- Added `vynx config show [--project <PATH>] [--json]` and `vynx config path [--project <PATH>] [--json]`.

## [0.4.1] - 2026-12-26
- Migrated Gemini CLI adapter to **Google Antigravity CLI (`agy`)** with official staging installer and legacy `gemini`/`agy` aliases.
- Added official CLI account quota queries (`codex app-server`, `agy usage --json`), reset countdowns, `vynx quota [--json]`, and auto-refresh on first visit to Token Stats in TUI and Studio.
- Full English localization across CLI, TUI, Studio, docs, and tests.

## [0.4.0] - 2026-12-25
- Extracted shared UI-independent `vynx-app::Controller` and launched graphical **VYNX Studio** on Slint 1.14 with all 9 screens.

## [0.3.3] - 2026-12-24
- Added isolated git worktrees (`--isolated`, `--parallel`, `--merge auto|manual|none`, `vynx worktrees prune`, diff viewing).

## [0.3.1] - 2026-12-23
- Added full-screen Ratatui + Crossterm TUI with 9 sections, interactive chat, model picker, and live cancellation.
