# VYNX 0.5.3.2

Open CMD, PowerShell, Windows Terminal, or Bash in your project directory and run `vynx` (or `vynx menu`). This launches the full-screen VYNX TUI built on **Ratatui + Crossterm** with arrow-key navigation. All classic subcommands remain available for automation and scripting.

| Command | Result |
|---|---|
| `vynx` / `vynx menu` | Full-screen TUI with 9 sections. Use `--classic` for the legacy line-based menu |
| `vynx setup` | "Models & Roles" screen in the TUI with a searchable model picker. Use `--classic` for line-based input |
| `vynx agents` | List detected CLIs and their versions |
| `vynx quota` | Query remaining account quotas via official CLIs (`codex`, `agy`); supports `--json` |
| `vynx config show` / `path` | Inspect effective merged configuration (global + project) and config paths; supports `--json` |
| `vynx trust` | Inspect requested permissions. After review, use `vynx trust --grant` or `vynx trust --revoke` |
| `vynx usage` | Input and output tokens from local project history. Dashes indicate missing data |
| `vynx run --agent codex --timeout 120 "Describe the project"` | Single task with a timeout |
| `vynx run --isolated "Describe the project"` | Single task in an isolated git worktree with automatic merge |
| `vynx team run --parallel "Task"` | Run independent team steps in parallel, each in its own worktree |
| `vynx worktrees prune` | Remove orphaned worktrees and temporary `vynx-*` branches |
| `vynx-studio` / `vynx-studio --project <path>` | Graphical VYNX Studio on Slint with 9 sections |

## What's New in 0.5.0 — Multi-Turn Chat, Claude Code CLI & Studio Team Builder

- **Multi-turn chat context**: TUI and Studio automatically include prior conversation turns in follow-up prompts, plus `vynx run --continue <RUN_ID>` in the CLI.
- **Claude Code CLI (`claude`)**: full 4th provider support (`ProviderId::Claude`, `ClaudeAdapter`, JSON result/usage/cost parsing, TUI presets, and Studio UI).
- **VYNX Studio Team Builder & Session Model**: edit team steps (agent, access, add/remove) directly in Models & Roles and set a per-session model override in Chat.
- **VYNX Studio History Parity**: filter by status, search tasks, toggle inline step diffs, export runs to `.vynx/exports/<id>.md`, and delete runs.
- **Release Automation**: added `.github/workflows/release.yml` and [CHANGELOG.md](CHANGELOG.md).

See [CHANGELOG.md](CHANGELOG.md) for the full release history (`0.3.1`–`0.5.0`).

## What's New in 0.4.5 — History Pruning & Studio Run Deletion

- **`vynx history prune --keep <N> [--json]`**: keep the `N` newest runs and delete older run directories safely.
- **Delete Runs in VYNX Studio**: added `Command::DeleteRun` / `AppEvent::RunDeleted` in `vynx-app::Controller` and a **Delete** button in Studio's Run History panel.

## What's New in 0.4.4 — History Filtering & Markdown Export

- **`vynx history --status <status> --search <text>`**: filter run history by status (`pending`, `running`, `succeeded`, `failed`, `cancelled`) and case-insensitive substring match on task or run ID.
- **`vynx history export <ID> [--output <FILE>]`**: export any saved run as a standalone Markdown report (metadata, step responses, token usage, modified files, merge summary, and diffs).

## What's New in 0.4.3 — History Cleanup & Studio Diff Viewer

- **`vynx history delete <ID> [--json]`**: safely delete a saved run and its step logs (with strict run-ID validation against path traversal).
- **VYNX Studio History Diff Toggle**: toggle **Show diff / Hide diff** in the Run History detail panel to inspect saved worktree step diffs directly inside Studio.

## What's New in 0.4.2 — Effective Config Inspection

- **`vynx config show [--project <PATH>] [--json]`**: inspect the effective merged configuration (global + project field-by-field merge, resolved binaries, models, timeouts, extra args, and effective team steps) in human-readable or JSON format.
- **`vynx config path [--project <PATH>] [--json]`**: print global and project configuration file paths and whether each file exists.

## What's New in 0.4.1 — Antigravity CLI, Account Quotas & English Localization

- **Google Antigravity CLI (`agy`)**: replaces legacy Gemini CLI with official headless `agy --output-format json` support, native `--mode plan` / `--mode accept-edits` / `--dangerously-skip-permissions`, and official staging installer from `antigravity.google/cli`. Legacy `gemini` and `agy` names remain accepted as aliases in CLI flags and `.vynx/config.json`.
- **Account Quota Queries**: query remaining rate-limit windows and reset countdowns directly through the installed official CLIs (`codex app-server` and `agy usage --json`) without VYNX ever reading tokens or credentials — available via `vynx quota [--json]`, automatically on first visit to Token Stats in TUI/Studio, and on demand via `r` / **Refresh quotas**.
- **Full English Localization**: CLI, TUI, VYNX Studio, docs, and tests are unified in English.

## What's New in 0.4.0 — VYNX Studio on Slint

- **Shared `vynx-app` layer**: run orchestration, cancellation, trust, config, history, and worktree pruning are extracted from the TUI into a UI-independent `Controller` communicating over `Command`/`AppEvent` channels. Both the TUI and Studio use it without duplicating logic.
- **Graphical `vynx-studio`**: dark VYNX palette, sidebar with active project, trust badge, navigation, and live CLI statuses (`--version`). Rendered with FemtoVG/OpenGL with a software fallback (no heavy Skia dependency).
- **All 9 sections**, matching the TUI: Chat (single agent, response stream, agent selector, isolated worktree), Agent Team (role chain or parallel worktrees, `auto|manual|none` merge, single-step cancel, worktree pruning), Diagnostics, Models & Roles (with external config modification guard), Run History (all projects / current project, step and file details), Project Trust (grant and revoke), Token Stats & Account Quotas (real CLI token counters from history plus account quota checks via official CLIs), Access Check (single read-only request that consumes quota), and Switch Project (available only while idle; never auto-grants trust).
- **Async `StudioBridge`**: dedicated background thread running a `tokio` runtime; commands are sent non-blockingly, events return to the Slint UI thread via `invoke_from_event_loop`, and closing the window sends `Shutdown` and waits up to 3 seconds for process trees to stop cleanly. The `StudioViewState` domain model has no Slint dependency and is unit-tested headlessly.
- **Build & CI**: Slint is pinned to `~1.14.1` (MSRV Rust 1.88, compatible with `unicode-width =0.2.0` in `ratatui 0.29.0`), with an `msrv` CI job and Linux X11/Wayland system dependencies.

## What's New in 0.3.3 — Worktrees & Parallel Runs

- **Isolated worktree engine**: for `--isolated` and `--parallel`, VYNX creates a dedicated working tree per step in `$VYNX_HOME/worktrees/<run-id>/<NN>-<role>-<tail>` and a branch `vynx-<run-id>-<NN>-<role>` from the base commit. The base commit is recorded in `RunRecord.base_commit` and `StepRecord.base_commit`. Step changes are committed to that branch (even on error/cancellation to preserve partial work and diffs). Once merged or discarded, the worktree and branch are cleaned up.
- **Working tree protection**: before creating a history record, VYNX verifies that the project is a git repository with a clean working tree. A dirty tree or missing git fails with a clear error without creating history.
- **Parallel runs**: `vynx team run --parallel` (`--jobs N`, default 2, max 16) executes independent steps concurrently, each in its own worktree with separate logs under `steps/NN-<role>/`. For single runs, use `vynx run --isolated`. Parallel steps do not receive outputs from other steps.
- **Result merging**: `--merge auto|manual|none` (in TUI: `Ctrl+M`):
  - `auto` — sequential `git merge --no-ff` in step order; on conflict, the merge is aborted (`git merge --abort`), the project stays clean, the conflicting branch is kept for manual resolution, and remaining branches are not merged automatically;
  - `manual` — branches from succeeded steps with changes are kept for `git merge <branch>` or `git cherry-pick <commit>`;
  - `none` — changes are discarded and branches/worktrees are deleted.
  A `MergeReport` (status, base commit, per-step statuses/branches/commits/conflicts) is saved in `RunRecord.merge` and displayed in `history show` and the TUI.
- **History & diff**: `vynx history show <ID> --diff` prints saved step diffs, branches, commits, and conflicts. `vynx worktrees prune [--json]` cleans up orphaned worktrees left behind by crashes.
- **TUI**: in Team view, `Ctrl+P` toggles sequential/parallel mode, `Ctrl+M` cycles merge strategy, `↑`/`↓` selects a step, `Ctrl+X` cancels the selected step, `Esc` cancels all, `Ctrl+D` opens the diff/conflict viewer; in History view, `d` or `Enter` opens the selected run's diff; in Chat, `Ctrl+I` and `/isolated [on|off]` toggle isolated worktree execution.
- **Safety & compatibility**: project trust is checked before launch (worktrees inherit the source project's trust); verified on SHA-256 git repositories, Windows paths, and CRLF; branch names are flat (no `/`) for Windows git compatibility.

## What's New in 0.3.1 — Terminal Experience

- **Ratatui + Crossterm TUI**: dark graphite-violet palette, 9-item sidebar, live agent status bar, modal dialogs. Falls back to line-based mode automatically when run without a TTY. Terminal raw mode and alternate screen are restored even on panic.
- **Keyboard navigation**: `↑`/`↓` in menus and lists, `←`/`→` for agent/access/settings selection, `Enter` to open/apply, `Esc` to return to the sidebar / close modals / quit.
- **Interactive Chat (tab 1)**: single-agent chat inside the TUI with response history, tokens, and step durations. `Tab` cycles agents, `F2` opens the model picker, `↑`/`↓` browses prompt history, `PgUp`/`PgDn` scrolls. Supported slash commands:
  - `/model [name|auto]` — session-only model override (`auto` reverts to project config);
  - `/agent <codex|antigravity|opencode>` — switch agent;
  - `/access <read-only|workspace-write|full-access>` — switch access mode;
  - `/team <task>` — immediately run the task as a team chain in tab 2;
  - `/clear`, `/help`.
- **Searchable model picker**: filterable list with curated presets, a default option, and manual entry of any exact model ID (including `provider/model` for OpenCode).
- **Live statuses & progress**: agents are probed in the background on startup, `F5`, and project switch. Active runs show a spinner, timer, current step, progress, tool events (`RunEvent`), and completed step answers.
- **Non-destructive cancellation**: `Esc` or `Ctrl+C` cancels the active run via a `watch` channel, stops the agent process tree, saves the run as `cancelled`, and keeps the TUI open.
- **Global shortcuts**: `F1` or `?` (outside text inputs) opens help, `F5` refreshes everything, `Alt+1`…`Alt+9` jumps directly to a section. Minimum terminal size is 64×16.

The shared `vynx-engine` executes steps, streams events, handles cancellation, and persists results. Default step timeout is 600 seconds. Common secret key patterns are heuristically redacted in logs and history — always review files before sharing them publicly.

**One terminal & desktop Studio for 15 official AI coding CLIs.**

VYNX is a Rust core, CLI/TUI, and desktop Studio that orchestrates already-installed official agent CLIs from one place: checks availability, runs single tasks and role chains (planner → builder → reviewer → …), and saves run history, responses, errors, and changed files.

VYNX does **not** call provider APIs directly, does **not** store logins, tokens, or API keys, and does **not** bypass limits. Authentication, billing, and rate limits remain inside the official CLIs and provider accounts.

> Status: `0.5.2` includes the core + CLI/TUI, shared `vynx-app` controller, graphical `vynx-studio` on Slint (all 9 sections + dynamic Models & Roles with preset cycling & filter + Team Presets + installed-only sidebar filter + history filter/diff/export/delete), unified `ProviderMeta` registry for 15 CLI providers, multi-turn chat (`--continue`), official CLI quota queries, and `vynx config` inspection.

---

## Contents

- [Quick Start](#quick-start)
- [Commands](#commands)
- [Access Modes](#access-modes)
- [How VYNX Launches Agents](#how-vynx-launches-agents)
- [Role Teams](#role-teams)
- [Configuration](#configuration)
- [History & Logs](#history--logs)
- [Output & Exit Codes](#output--exit-codes)
- [Errors & Hints](#errors--hints)
- [Security & Limitations](#security--limitations)
- [Architecture](#architecture)
- [Development & Testing](#development--testing)
- [Roadmap](#roadmap)

---

## Quick Start

Requirements:

- Rust 1.88+ and Cargo (tested on Rust 1.99, edition 2024);
- at least one supported official CLI installed and signed in (can be installed from VYNX Studio);
- `git` in `PATH` — optional, required for changed-file tracking and worktree isolation.

### Installing Agents in Studio

Codex and OpenCode require internet access and [Node.js LTS with npm](https://nodejs.org/). Antigravity CLI (`agy`) is installed via its official installer from `antigravity.google/cli`. Click **Download** next to an agent in the sidebar, or install/update CLIs from **Diagnostics**.

On each click, Studio fetches the latest official CLI (`@openai/codex`, `@opencode/cli`, or `antigravity.google/cli`) and verifies `--version` before atomically switching the active copy. Copy the login command from Diagnostics and run it in your terminal (PowerShell on Windows).

Managed copies are stored under `$VYNX_HOME/cli` (default `~/.vynx/cli`). Both Studio and CLI resolve binaries in order: explicit `providers.<agent>.binary` → Studio-managed copy → `PATH`. System installations and `PATH` are never modified.

### Building from Source

```powershell
cargo install --path crates/vynx-cli
# or build directly:
cargo build --release
# binary: target\release\vynx.exe
```

Typical workflow:

```powershell
# 1. Check which agents are installed and runnable
vynx doctor

# 2. Initialize project config (.vynx/config.json)
vynx init --project .\click-fix

# 3. Run a single agent
vynx run --agent codex --project .\click-fix "Fix the double-click bug and add a test"

# 4. Preview the team plan and agent availability without running
vynx team run --project .\click-fix --plan

# 5. Run the chain: planner (Antigravity) -> builder (Codex) -> reviewer (OpenCode)
vynx team run --project .\click-fix "Fix the double-click bug and add a test"

# 6. Inspect history
vynx history
vynx history show <ID>
```

Sign in using each CLI's own command — VYNX never stores credentials:

| Agent | CLI binary | Install method | Sign-in / setup |
| --- | --- | --- | --- |
| Codex | `codex` | `npm install -g @openai/codex` | `codex login` |
| Antigravity | `agy` | official installer (`antigravity.google/cli`) | `agy login` |
| OpenCode | `opencode` | `npm install -g @opencode/cli` | `opencode auth login` |
| Claude Code | `claude` | `npm install -g @anthropic-ai/claude-code` | `claude login` |
| WorkBuddy | `codebuddy` | `npm install -g @tencent-ai/codebuddy-code` | `codebuddy login` |
| ZCode (GLM) | `zcode` | `npm install -g zcode-app-cli` | run `zcode` or set `ZAI_API_KEY` / `BIGMODEL_API_KEY` |
| Kimi Code | `kimi` | `npm install -g @moonshot-ai/kimi-code` | `kimi login` |
| Qwen Code | `qwen` | `npm install -g @qwen-code/qwen-code` | run `qwen` (OAuth) or set `DASHSCOPE_API_KEY` / `OPENAI_API_KEY` |
| GitHub Copilot | `copilot` | `npm install -g @github/copilot` | `copilot login` (or `gh auth login`) |
| Aider | `aider` | `uv tool install aider-chat` | set `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` |
| Cline | `cline` | `npm install -g cline` | `cline auth` |
| Goose | `goose` | native binary (`block.github.io/goose`) | `goose configure` |
| Mistral Vibe | `vibe` | `uv tool install mistral-vibe` | run `vibe` or set `MISTRAL_API_KEY` |
| Roo Code | `roo` | `npm install -g @quantum-ai/roo-code-cli` | run `roo` or set your provider API key |
| Kilo Code | `kilocode` | `npm install -g @kilocode/cli` | `kilocode auth` |

---

## Commands

General syntax: `vynx <command> [options]`. Help: `vynx --help`, `vynx run --help`, etc.

### `vynx doctor`

Checks whether each agent executable is found and responds to `--version` (10 s timeout). Does not verify login state; login hints are shown alongside each provider.

```text
vynx doctor [--project <PATH>] [--json]
```

- `--project <PATH>` — load `<PATH>/.vynx/config.json` (custom binaries, models, extra args);
- `--json` — print status array as JSON.

Exits with `0` if at least one agent is available, otherwise `1`.

### `vynx quota`

Queries remaining account quota windows and reset countdowns via the installed official CLIs (`codex app-server` and `agy usage --json`) without reading or storing credentials. OpenCode does not expose account quota via its CLI.

```text
vynx quota [--project <PATH>] [--json]
```

Exits with `0` if at least one provider returned quota data, otherwise `1`.

### `vynx providers`

Lists detected agents, versions, paths, and availability. Same flags: `[--project <PATH>] [--json]`. Exits with `1` if no agent is available.

### `vynx init`

Creates a template `.vynx/config.json` in the project directory.

```text
vynx init [--project <PATH>] [--force]
```

Existing files are not overwritten without `--force`.

### `vynx run`

Runs a single agent on a single task.

```text
vynx run --agent <codex|antigravity|opencode> [--project <PATH>] [TASK]
         [--prompt <TEXT> | --task-file <FILE>]
         [--access <read-only|workspace-write|full-access>]
         [--model <MODEL>] [--isolated] [--merge <auto|manual|none>]
         [--json] [-q|--quiet]
```

- `--agent` — required;
- `--project` — project directory (default `.`), also used as the agent's working directory;
- task input is taken from the first available source: positional `TASK`, `--prompt`, `--task-file`, or non-TTY stdin. Empty tasks fail;
- `--access` — overrides `default_access` from project config (default `read-only`);
- `--model` — overrides provider `model`;
- `--isolated` — run in an isolated git worktree (requires a clean git repo);
- `--merge <auto|manual|none>` — merge strategy (only with `--isolated`, default `auto`);
- `--json` — emit only the final `RunRecord` JSON to stdout;
- `--quiet` (`-q`) — hide progress output, keeping only the final answer and summary.

### `vynx team run`

Runs the role chain defined in project config — sequentially or in parallel worktrees.

```text
vynx team run [--project <PATH>] [TASK]
              [--prompt <TEXT> | --task-file <FILE>]
              [--plan] [--parallel] [--jobs <N>] [--merge <auto|manual|none>]
              [--json] [-q|--quiet]
```

- `--plan` — print steps, roles, agents, access modes, models, and availability without running anything (exits `0`);
- `--parallel` — run independent steps concurrently in separate git worktrees;
- `--jobs <N>` — max concurrent steps with `--parallel` (1–16, default 2);
- `--merge <auto|manual|none>` — merge strategy with `--parallel` (default `auto`).

**Sequential mode (default):** steps run in order. Each step receives its role instructions, the original task, and prior step answers (up to 8,000 chars shared across the last 8 steps). On the first failed step, the chain stops and remaining steps stay `pending`.

**Parallel mode (`--parallel`):** each step receives its role instructions and the original task without other steps' answers, runs in its own worktree, and logs to its own folder. After all steps finish, `--merge` is applied.

### `vynx history`

```text
vynx history [--project <PATH>] [--status <STATUS>] [--search <TEXT>] [--limit <N>] [--json]
vynx history show <ID> [--json] [--final] [--diff]
vynx history export <ID> [--output <FILE>]
vynx history delete <ID> [--json]
vynx history prune --keep <N> [--json]
```

- `history` — list runs newest first (default limit 20);
- `history show <ID>` — full run details, step answers, errors, changed files, log paths, and worktree/merge info;
- `--json` — full `RunRecord` as JSON;
- `--final` — print only the last non-empty final response (mutually exclusive with `--json`);
- `--diff` — print saved worktree diffs (up to 32 KiB per step).

### `vynx worktrees prune`

```text
vynx worktrees prune [--json]
```

Removes orphaned worktrees in `$VYNX_HOME/worktrees` and temporary `vynx-*` branches.

---

## Access Modes

VYNX translates three access levels into each CLI's native flags:

| VYNX Mode | Meaning | Codex | Antigravity | OpenCode |
| --- | --- | --- | --- | --- |
| `read-only` | read and analyze only | `--sandbox read-only` | `--mode plan` | `--agent plan` |
| `workspace-write` | edit files in the project | `--sandbox workspace-write` | `--mode accept-edits` | default agent without `--auto` |
| `full-access` | commands and edits without approval | `--sandbox danger-full-access` | `--dangerously-skip-permissions` | `--auto` |

Important:

- these are **native CLI modes**, not an OS sandbox. VYNX does not restrict network access or enforce OS-level isolation;
- `full-access` allows edits and commands without prompts; VYNX warns in stderr before running;
- agents run non-interactively, so interactive approval prompts inside a CLI cannot be answered;
- `extra_args` are validated to prevent overriding access-mode or sandbox flags.

---

## How VYNX Launches Agents

Processes are spawned directly **without a shell**: program path + argument vector. Task text can never be interpreted as flags:

- **Codex** — prompt passed on stdin:

  ```text
  codex exec --json --skip-git-repo-check --sandbox <mode> [--model <model>] [extra_args] -
  ```

- **Antigravity** — prompt passed as the value of `-p`:

  ```text
  agy --output-format json [--mode <mode> | --dangerously-skip-permissions] [--model <model>] [extra_args] -p <task>
  ```

- **OpenCode** — prompt passed after `--`:

  ```text
  opencode run --format json [--agent plan | --auto] [--model <model>] [extra_args] -- <task>
  ```

Structured output is required by default. Use `--plain-text` (or `plain_text: true` in config) for plain-text compatibility mode.

---

## Role Teams

Default chain (when `team` is omitted in project config):

| # | Role | Agent | Default Access | Purpose |
| --- | --- | --- | --- | --- |
| 1 | `planner` | Antigravity | `read-only` | explores the project and writes a step-by-step plan |
| 2 | `builder` | Codex | `workspace-write` | implements the plan and verifies with builds/tests |
| 3 | `reviewer` | OpenCode | `read-only` | reviews changes and lists findings |

Available roles: `planner`, `builder`, `reviewer`, `fixer`, `custom`.

- Default access is `read-only` for `planner`, `reviewer`, and `custom`; `workspace-write` for `builder` and `fixer`.
- `custom` requires `instructions` and recommends `name`.
- Custom `instructions` can also override built-in role prompts.
- `team: []` is a configuration error; remove the `team` field to restore defaults.

---

## Configuration

Configuration files are standard UTF-8 JSON.

| Scope | Path |
| --- | --- |
| Global config | `$VYNX_HOME/config.json`, else `~/.vynx/config.json` (`%USERPROFILE%\.vynx\config.json` on Windows) |
| Project config | `<project>/.vynx/config.json` |
| History | `$VYNX_HOME/history/` (or `~/.vynx/history/`) |

Setting `VYNX_HOME` relocates the entire state root (config, trust store, CLI copies, worktrees, and history).

### Global Config

```json
{
  "providers": {
    "codex": {
      "binary": "codex",
      "model": "your-codex-model",
      "extra_args": []
    },
    "antigravity": {
      "binary": "agy",
      "model": "your-antigravity-model"
    },
    "opencode": {
      "binary": "opencode",
      "model": "provider/model"
    }
  }
}
```

- `binary` — executable name or path. Defaults to `codex` / `agy` / `opencode` in `PATH`. The legacy provider key `gemini` is accepted as an alias for `antigravity`.
- `model` — optional model ID passed in the CLI's native format.
- `extra_args` — extra CLI flags appended before the prompt.

### Project Config

```json
{
  "version": 1,
  "name": "click-fix",
  "default_access": "read-only",
  "providers": {
    "codex": {
      "model": "your-codex-model"
    }
  },
  "team": [
    { "role": "planner", "agent": "antigravity" },
    { "role": "builder", "agent": "codex", "access": "workspace-write" },
    { "role": "custom", "name": "security", "agent": "opencode", "instructions": "Check changes for secret leaks." },
    { "role": "reviewer", "agent": "opencode" }
  ]
}
```

Merge rules:

- project settings override global settings **field by field**;
- non-empty `extra_args` in project config replaces global `extra_args`; an empty array inherits global `extra_args`;
- `--model` on the command line overrides both project and global config;
- `team` is project-only.

---

## History & Logs

Stored under `$VYNX_HOME/history/`. One run per directory:

```text
history/
  20261225-143012-a1b2c3/
    run.json
    steps/
      01-planner/
        stdout.log
        stderr.log
      02-builder/
        stdout.log
        stderr.log
      03-reviewer/
        stdout.log
        stderr.log
```

- Run IDs use UTC `YYYYMMDD-HHMMSS-xxxxxx`;
- `run.json` is updated atomically at creation and before/after each step;
- raw stdout/stderr logs are capped at 16 MiB per stream in memory with heuristic secret redaction;
- changed files are detected by comparing `git status --porcelain=v1 -z --untracked-files=all` snapshots (with SHA-256 content hashes up to a 128 MiB budget per snapshot).

---

## Output & Exit Codes

In text mode, streams are cleanly separated:

- **stdout**: human/pipeline output (`run` final answer, `team run` markdown report, `history`, or a single JSON document with `--json`);
- **stderr**: live progress, headers, warnings, and summary.

Exit codes:

| Code | Meaning |
| --- | --- |
| `0` | success; for `doctor`/`providers` — at least one agent available; for `team run --plan` — plan printed |
| `1` | execution, config, or validation error; stopped team chain; no available agents in `doctor`/`providers`; missing run in `history show` |
| `130` | cancelled by user (`Ctrl+C`) |
| `2` | CLI argument parsing error (`clap`) |

---

## Errors & Hints

When a step fails, VYNX heuristically classifies common failure patterns (`quota`, `auth`, `command_not_found`, `timeout`) and attaches an actionable hint. Classification is a best-effort hint, not a diagnosis.

---

## Security & Limitations

- **No OS sandbox**: isolation is provided by the underlying official CLIs.
- **No credential storage**: VYNX never reads provider auth files or stores API keys/tokens. Account quotas are queried only by invoking the official CLIs (`codex app-server`, `agy usage --json`).
- **No rate-limit bypassing**: VYNX never switches accounts or retries around quotas.
- **Unencrypted history**: tasks, prompts, answers, and logs are stored in plain text under `$VYNX_HOME/history` (with best-effort secret redaction).
- **Worktree isolation is not an OS sandbox**: worktrees protect your working copy during runs and simplify merges, but the agent still runs with your OS user permissions.

---

## Architecture

```text
crates/
  vynx-core/     UI/process-free core: models, config, roles, run records, history store, git snapshots, worktrees, trust
  vynx-agents/   official CLI adapters (codex, antigravity, opencode), installer, parser, process runner, quota queries, failure classifier
  vynx-engine/   shared execution engine for single/team/isolated/parallel runs and watch-based cancellation
  vynx-app/      UI-independent async Controller (Command / AppEvent), runner, and sync domain ops
  vynx-studio/   Slint desktop app (9 screens, dark theme, StudioBridge, headless-testable StudioViewState)
  vynx-cli/      CLI & Ratatui TUI binary (vynx) + integration tests
tests/
  fixtures/      shared fake_agent.rs used by vynx-app, vynx-cli, and vynx-studio tests
```

---

## Development & Testing

Run VYNX Studio:

```powershell
cargo run -p vynx-studio
cargo run -p vynx-studio -- --project .\my-project
cargo build --release -p vynx-studio   # target\release\vynx-studio.exe
```

On Ubuntu/Debian, install Slint's system headers:

```bash
sudo apt-get install -y libfontconfig-dev libfreetype-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libegl1-mesa-dev libgl1-mesa-dev libdbus-1-dev
```

Run checks and tests:

```powershell
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo build --locked --workspace --release
```

Integration tests require `rustc` and `git` in `PATH` and make no network calls.

---

## Roadmap

1. ~~Rust core + CLI (`doctor`, `providers`, `init`, `run`, `team run`, `history`)~~ — done.
2. ~~Roles & sequential chain with context handoff~~ — done.
3. ~~History, responses, errors, changed files, configuration~~ — done.
4. ~~VYNX Studio on Slint (0.4.0)~~ — done.
5. ~~Parallel worktree execution & merging (0.3.3)~~ — done.
