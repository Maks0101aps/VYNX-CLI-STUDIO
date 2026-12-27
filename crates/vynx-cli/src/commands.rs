pub(crate) mod menu;
use std::collections::BTreeMap;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use crate::cli::*;
use crate::render::*;
use tokio::sync::{mpsc, watch};
use vynx_agents::{ProviderStatus, RunEvent, fetch_quota, probe};
use vynx_core::config::{
    ProjectConfig, ProviderConfig, global_config_path, load_global_config, load_project_config,
    project_config_path, resolved_providers, save_project_config,
};
use vynx_core::git;
use vynx_core::trust;
use vynx_core::worktree;
use vynx_core::{
    AccessMode, MergeStrategy, ProjectRef, ProviderId, RunKind, RunRecord, RunStatus, RunStore,
    StepRecord, VynxError, format_duration, new_run_id,
};
use vynx_engine::step_timeout;

pub async fn dispatch(cli: Cli) -> Result<i32, VynxError> {
    match cli.command {
        Command::Menu { classic: true } => menu::menu().await,
        Command::Menu { classic: false } => crate::tui::run(None, crate::tui::StartTab::Home).await,
        Command::Setup {
            project,
            classic: true,
        } => menu::setup(&project).await,
        Command::Setup {
            project,
            classic: false,
        } => crate::tui::run(Some(&project), crate::tui::StartTab::Settings).await,
        Command::Usage { project } => menu::usage(&project),
        Command::Quota(args) => cmd_quota(args).await,
        Command::Doctor(args) => cmd_doctor(args).await,
        Command::Providers(args) => cmd_providers(args).await,
        Command::Init(args) => cmd_init(args),
        Command::Run(args) => cmd_run(args).await,
        Command::Team(args) => match args.command {
            TeamCommand::Run(run) => cmd_team_run(run).await,
        },
        Command::History(args) => cmd_history(args),
        Command::Trust(args) => cmd_trust(args),
        Command::Worktrees(args) => cmd_worktrees(args),
        Command::Config(args) => cmd_config(args),
        Command::Mcp(args) => cmd_mcp(args),
        Command::Skills(args) => cmd_skills(args),
        Command::Connectors(args) => cmd_connectors(args),
        Command::Update(args) => cmd_update(args).await,
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

pub(crate) fn canonical_project(path: &Path) -> Result<PathBuf, VynxError> {
    vynx_app::helpers::canonical_project(path)
}

pub(crate) fn project_name(project: &Path, config: &ProjectConfig) -> String {
    vynx_app::helpers::project_name(project, config)
}

pub(crate) fn provider_cfg(
    configs: &BTreeMap<ProviderId, ProviderConfig>,
    provider: ProviderId,
) -> ProviderConfig {
    vynx_app::helpers::provider_cfg(configs, provider)
}

pub(crate) fn load_configs(
    project: &Path,
) -> Result<(ProjectConfig, BTreeMap<ProviderId, ProviderConfig>), VynxError> {
    let project_cfg = load_project_config(project)?;
    trust::check_trust(project, &project_cfg, &trust::trust_store_path())?;
    let global = load_global_config(&global_config_path())?;
    let configs = resolved_providers(&project_cfg, &global);
    Ok((project_cfg, configs))
}

fn configs_for_optional_project(
    project: Option<&Path>,
) -> Result<BTreeMap<ProviderId, ProviderConfig>, VynxError> {
    let global = load_global_config(&global_config_path())?;
    match project {
        Some(project) => {
            let project_cfg = load_project_config(project)?;
            trust::check_trust(project, &project_cfg, &trust::trust_store_path())?;
            Ok(resolved_providers(&project_cfg, &global))
        }
        None => Ok(resolved_providers(&ProjectConfig::default(), &global)),
    }
}

async fn probe_all(configs: &BTreeMap<ProviderId, ProviderConfig>) -> Vec<ProviderStatus> {
    let mut set = tokio::task::JoinSet::new();
    for (idx, provider) in ProviderId::ALL.into_iter().enumerate() {
        let cfg = provider_cfg(configs, provider);
        set.spawn(async move { (idx, probe(provider, &cfg).await) });
    }
    let mut indexed = Vec::with_capacity(ProviderId::ALL.len());
    while let Some(res) = set.join_next().await {
        if let Ok(item) = res {
            indexed.push(item);
        }
    }
    indexed.sort_by_key(|(idx, _)| *idx);
    indexed.into_iter().map(|(_, status)| status).collect()
}

async fn probe_providers(
    configs: &BTreeMap<ProviderId, ProviderConfig>,
    providers: &[ProviderId],
) -> BTreeMap<ProviderId, ProviderStatus> {
    let mut statuses = BTreeMap::new();
    for provider in providers {
        let status = probe(*provider, &provider_cfg(configs, *provider)).await;
        statuses.insert(*provider, status);
    }
    statuses
}

/// Extract task text from positional arg, --prompt, --task-file, or stdin.
fn resolve_task(input: &TaskInput) -> Result<String, VynxError> {
    let raw = if let Some(task) = &input.task {
        task.clone()
    } else if let Some(prompt) = &input.prompt {
        prompt.clone()
    } else if let Some(file) = &input.task_file {
        std::fs::read_to_string(file).map_err(|err| {
            VynxError::message(format!(
                "failed to read task file {}: {err}",
                display_path(file)
            ))
        })?
    } else if !std::io::stdin().is_terminal() {
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        buffer
    } else {
        return Err(VynxError::message(
            "no task specified: pass text as an argument, via --prompt, --task-file, or stdin (e.g. vynx run --agent codex \"fix bug\")",
        ));
    };

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VynxError::message(
            "task text is empty: provide a non-empty task description",
        ));
    }
    Ok(trimmed.to_string())
}

fn spawn_event_printer() -> (mpsc::UnboundedSender<RunEvent>, tokio::task::JoinHandle<()>) {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let handle = tokio::spawn(async move {
        while let Some(event) = receiver.recv().await {
            print_run_event(&event);
        }
    });
    (sender, handle)
}

fn spawn_ctrl_c_watcher() -> (watch::Receiver<bool>, tokio::task::JoinHandle<()>) {
    let (sender, receiver) = watch::channel(false);
    let handle = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = sender.send(true);
        }
    });
    (receiver, handle)
}

fn exit_code_for(status: RunStatus) -> i32 {
    match status {
        RunStatus::Succeeded => 0,
        RunStatus::Cancelled => 130,
        _ => 1,
    }
}

fn print_access_warning(access: AccessMode, step_label: &str) {
    if access == AccessMode::FullAccess {
        eprintln!(
            "Warning: {step_label} is running in full-access mode — the agent may modify files and run commands without confirmation."
        );
    }
}

/// Remove orphaned worktrees from finished or missing runs (silently).
pub(crate) fn prune_worktrees_quietly(store: &RunStore) {
    vynx_app::ops::prune_worktrees_quietly(store);
}

// ---------------------------------------------------------------------------
// doctor / providers / init
// ---------------------------------------------------------------------------

async fn cmd_doctor(args: DoctorArgs) -> Result<i32, VynxError> {
    let project = args.project.as_deref().map(canonical_project).transpose()?;
    let configs = configs_for_optional_project(project.as_deref())?;
    let statuses = probe_all(&configs).await;
    let any_available = statuses.iter().any(|status| status.available);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&statuses)?);
        return Ok(if any_available { 0 } else { 1 });
    }

    println!("VYNX doctor — agent diagnostics");
    println!("Checks CLI version only. To test live access, choose option 8 in the vynx menu.");
    if let Some(project) = &project {
        println!("Project: {}", display_path(project));
    }
    println!();

    for status in &statuses {
        if status.available {
            println!(
                "[ok]   {} ({}) — {}",
                status.provider.title(),
                status.provider,
                status.version.as_deref().unwrap_or("version unknown")
            );
            if let Some(binary) = &status.binary {
                println!("       {binary}");
            }
            if let Some(warning) = &status.warning {
                println!("       warning: {warning}");
            }
        } else if let Some(binary) = &status.binary {
            println!(
                "[!!]   {} ({}) — found, but failed to start: {binary}",
                status.provider.title(),
                status.provider
            );
            if let Some(error) = &status.error {
                println!("       {error}");
            }
        } else {
            println!(
                "[--]   {} ({}) — not found",
                status.provider.title(),
                status.provider
            );
            if let Some(error) = &status.error {
                println!("       {error}");
            }
        }
    }

    println!();
    if any_available {
        println!("Ready to work: at least one agent is available.");
    } else {
        println!("No agents available: install at least one official CLI.");
    }
    println!();
    println!("Sign in using the official CLIs — VYNX does not store credentials or tokens:");
    for status in &statuses {
        println!("  {}: {}", status.provider, status.login_hint);
    }

    Ok(if any_available { 0 } else { 1 })
}

async fn cmd_providers(args: ProvidersArgs) -> Result<i32, VynxError> {
    let project = args.project.as_deref().map(canonical_project).transpose()?;
    let configs = configs_for_optional_project(project.as_deref())?;
    let statuses = probe_all(&configs).await;
    let any_available = statuses.iter().any(|status| status.available);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&statuses)?);
    } else {
        for status in &statuses {
            if status.available {
                println!(
                    "[ok] {:<8} ready — {} ({})",
                    status.provider.as_str(),
                    status.version.as_deref().unwrap_or("version unknown"),
                    status.binary.as_deref().unwrap_or(&status.requested)
                );
                if let Some(warning) = &status.warning {
                    println!("     warning: {warning}");
                }
            } else {
                println!(
                    "[--] {:<8} unavailable — {}",
                    status.provider.as_str(),
                    status.error.as_deref().unwrap_or("not found")
                );
            }
        }
    }

    Ok(if any_available { 0 } else { 1 })
}

fn cmd_init(args: InitArgs) -> Result<i32, VynxError> {
    let project = canonical_project(&args.project)?;
    let path = project_config_path(&project);

    if path.exists() && !args.force {
        return Err(VynxError::message(format!(
            "settings already exist: {}\nUse `vynx init --force` to overwrite them.",
            display_path(&path)
        )));
    }

    let config = ProjectConfig::template();
    save_project_config(&project, &config)?;
    let name = project_name(&project, &config);

    println!(
        "Created project settings for \"{name}\": {}",
        display_path(&path)
    );
    println!(
        "Default team: planner (Antigravity, read-only) → builder (Codex, workspace-write) → reviewer (OpenCode, read-only)."
    );
    if let Some(hint) = trust::init_trust_hint(&project) {
        println!("{hint}");
    }
    println!(
        "Check agents: vynx doctor --project \"{}\"",
        display_path(&project)
    );
    Ok(0)
}

// ---------------------------------------------------------------------------
// run — single agent
// ---------------------------------------------------------------------------

async fn cmd_run(args: RunArgs) -> Result<i32, VynxError> {
    let project = canonical_project(&args.project)?;
    let (project_cfg, configs) = load_configs(&project)?;
    let raw_task = resolve_task(&args.input)?;
    let task = if let Some(prev_id) = args.continue_run.as_deref() {
        let store = RunStore::from_env();
        let prev = store.load(prev_id)?;
        let mut turns = vec![vynx_core::roles::ChatTurn {
            role: "User",
            content: &prev.task,
        }];
        if let Some(reply) = prev.last_final_response() {
            turns.push(vynx_core::roles::ChatTurn {
                role: "Assistant",
                content: reply,
            });
        }
        vynx_core::roles::build_followup_prompt(&turns, &raw_task)
    } else {
        raw_task
    };
    let provider: ProviderId = args.agent.into();
    let access = args
        .access
        .map(AccessMode::from)
        .or(project_cfg.default_access)
        .unwrap_or(AccessMode::ReadOnly);
    let config = provider_cfg(&configs, provider);
    let timeout_secs = step_timeout(args.timeout, &config);

    let model_override = match args.model.as_deref() {
        Some(value) => match value.trim() {
            "" => return Err(VynxError::message("--model cannot be empty")),
            trimmed => Some(trimmed.to_string()),
        },
        None => None,
    };
    let model = model_override.clone().or_else(|| config.model.clone());

    // Check availability before creating a history record.
    let status = probe(provider, &config).await;
    if !status.available {
        let mut message = format!("agent {} is currently unavailable", provider.title());
        if let Some(error) = &status.error {
            message.push_str(&format!(": {error}"));
        }
        message.push_str(&format!(
            "\nCheck installation: vynx doctor --project \"{}\"",
            display_path(&project)
        ));
        return Err(VynxError::message(message));
    }

    let name = project_name(&project, &project_cfg);
    let git_before = git::snapshot(&project);
    let merge_strategy = args
        .merge
        .map(MergeStrategy::from)
        .unwrap_or(MergeStrategy::Auto);
    // Isolated runs require a clean git repository:
    // validate before creating a history record.
    let base_commit = if args.isolated {
        Some(worktree::ensure_clean_for_worktree(&project)?)
    } else {
        None
    };
    let run_id = new_run_id();
    let log_rel = "steps/01-task".to_string();

    let mut step = StepRecord::new_pending(1, "task", provider, access, model.clone());
    step.log_dir = Some(log_rel.clone());
    step.base_commit = base_commit.clone();

    let mut record = RunRecord::new_pending(
        run_id.clone(),
        RunKind::Single,
        task.clone(),
        ProjectRef {
            name,
            path: project.to_string_lossy().into_owned(),
        },
        git_before.branch.clone(),
        vec![step],
    );
    record.isolated = args.isolated;
    record.base_commit = base_commit.clone();

    let store = RunStore::from_env();
    let run_dir = store.run_dir(&run_id);
    store.create(&record)?;

    let show_progress = !args.quiet && !args.json;
    if show_progress {
        let branch = git_before
            .branch
            .as_deref()
            .map(|branch| format!(", branch {branch}"))
            .unwrap_or_default();
        eprintln!(
            "Project: \"{}\" ({}){}",
            record.project.name,
            display_path(&project),
            branch
        );
        eprintln!(
            "Agent: {} · access: {} ({}) · model: {} · timeout: {timeout_secs}s",
            provider.title(),
            access.as_str(),
            access.label(),
            model.as_deref().unwrap_or("CLI default")
        );
        if let Some(base) = &base_commit {
            eprintln!(
                "Mode: isolated worktree (base {}) · merge: {}",
                worktree::short_commit(base),
                merge_strategy.as_str()
            );
        }
        eprintln!("Run: {run_id}");
    }
    if !args.json {
        print_access_warning(access, "agent run");
    }

    let (cancel, watcher) = spawn_ctrl_c_watcher();
    let (events, printer) = if show_progress {
        let (tx, handle) = spawn_event_printer();
        (Some(tx), Some(handle))
    } else {
        (None, None)
    };
    let execution = vynx_engine::Execution {
        project: &project,
        configs: &configs,
        team: None,
        timeout: args.timeout,
        plain_text: args.plain_text,
        cancel,
        cancel_step: None,
        events,
        isolated: args.isolated,
        parallel: false,
        jobs: 1,
        merge: merge_strategy,
    };
    let result = execution
        .execute(&mut record, &store, &git_before, |_| {}, |_| {})
        .await;
    watcher.abort();
    if let Some(handle) = printer {
        let _ = handle.await;
    }
    result?;
    if args.isolated {
        prune_worktrees_quietly(&store);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&record)?);
    } else {
        print_single_final(&record);
        print_summary(&record, &run_dir, false);
    }

    Ok(exit_code_for(record.status))
}

// ---------------------------------------------------------------------------
// team run — role pipeline
// ---------------------------------------------------------------------------

pub(crate) fn safe_slug(text: &str) -> String {
    vynx_app::helpers::log_slug(text)
}

async fn cmd_team_run(args: TeamRunArgs) -> Result<i32, VynxError> {
    let project = canonical_project(&args.project)?;
    let (project_cfg, configs) = load_configs(&project)?;
    let name = project_name(&project, &project_cfg);
    let team = project_cfg.effective_team();

    let mut needed: Vec<ProviderId> = Vec::new();
    for step in &team {
        if !needed.contains(&step.agent) {
            needed.push(step.agent);
        }
    }
    let statuses = probe_providers(&configs, &needed).await;

    // --- --plan mode: show plan and availability without running ---
    if args.plan {
        if args.json {
            let steps: Vec<serde_json::Value> = team
                .iter()
                .enumerate()
                .map(|(index, step)| {
                    let status = &statuses[&step.agent];
                    let cfg = provider_cfg(&configs, step.agent);
                    serde_json::json!({
                        "index": index + 1,
                        "role": step.effective_name(),
                        "agent": step.agent,
                        "access": step.effective_access(),
                        "model": cfg.model,
                        "available": status.available,
                        "version": status.version,
                        "error": status.error,
                    })
                })
                .collect();
            let payload = serde_json::json!({
                "project": {
                    "name": name,
                    "path": project.to_string_lossy(),
                },
                "steps": steps,
            });
            println!("{}", serde_json::to_string_pretty(&payload)?);
            return Ok(0);
        }

        println!(
            "Team plan · project \"{name}\" ({})",
            display_path(&project)
        );
        if args.parallel {
            println!(
                "Mode: parallel, up to {} concurrent steps, each in its own worktree · merge: {}",
                args.jobs.unwrap_or(2),
                args.merge
                    .map(MergeStrategy::from)
                    .unwrap_or(MergeStrategy::Auto)
                    .as_str()
            );
        }
        for (index, step) in team.iter().enumerate() {
            let status = &statuses[&step.agent];
            let cfg = provider_cfg(&configs, step.agent);
            let availability = if status.available {
                format!(
                    "ready ({})",
                    status.version.as_deref().unwrap_or("version unknown")
                )
            } else {
                format!(
                    "unavailable: {}",
                    status.error.as_deref().unwrap_or("not found")
                )
            };
            println!(
                "  {}. {} · {} · {} · model: {} · {}",
                index + 1,
                step.effective_name(),
                step.agent.title(),
                step.effective_access(),
                cfg.model.as_deref().unwrap_or("CLI default"),
                availability
            );
        }
        println!();
        let unavailable: Vec<String> = needed
            .iter()
            .filter(|provider| !statuses[*provider].available)
            .map(|provider| provider.title().to_string())
            .collect();
        if unavailable.is_empty() {
            println!(
                "All agents available. Run: vynx team run --project \"{}\" \"task text\"",
                display_path(&project)
            );
        } else {
            println!(
                "Unavailable: {}. Install the CLI or update the team in .vynx/config.json.",
                unavailable.join(", ")
            );
        }
        return Ok(0);
    }

    let task = resolve_task(&args.input)?;

    // Preflight check: do not start the pipeline if any required agent is missing.
    let unavailable: Vec<&ProviderStatus> = needed
        .iter()
        .filter_map(|provider| statuses.get(provider))
        .filter(|status| !status.available)
        .collect();
    if !unavailable.is_empty() {
        let mut lines = vec!["team run aborted: some agents are unavailable".to_string()];
        for status in unavailable {
            lines.push(format!(
                "  {}: {}",
                status.provider.title(),
                status.error.as_deref().unwrap_or("not found")
            ));
        }
        lines.push(format!(
            "Check: vynx doctor --project \"{}\"",
            display_path(&project)
        ));
        return Err(VynxError::message(lines.join("\n")));
    }

    let git_before = git::snapshot(&project);
    let run_id = new_run_id();
    let total = team.len();
    let parallel = args.parallel;
    let jobs = args.jobs.unwrap_or(2);
    let merge_strategy = args
        .merge
        .map(MergeStrategy::from)
        .unwrap_or(MergeStrategy::Auto);
    // Parallel execution requires a clean git repository: validate before creating a history record.
    let base_commit = if parallel {
        Some(worktree::ensure_clean_for_worktree(&project)?)
    } else {
        None
    };

    let steps: Vec<StepRecord> = team
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let provider = step.agent;
            let mut record = StepRecord::new_pending(
                index + 1,
                step.effective_name(),
                provider,
                step.effective_access(),
                provider_cfg(&configs, provider).model,
            );
            record.log_dir = Some(format!(
                "steps/{:02}-{}",
                index + 1,
                safe_slug(&record.role)
            ));
            record.base_commit = base_commit.clone();
            record
        })
        .collect();

    let mut record = RunRecord::new_pending(
        run_id.clone(),
        RunKind::Team,
        task.clone(),
        ProjectRef {
            name,
            path: project.to_string_lossy().into_owned(),
        },
        git_before.branch.clone(),
        steps,
    );
    record.isolated = parallel;
    record.parallel = parallel;
    record.base_commit = base_commit.clone();

    let store = RunStore::from_env();
    let run_dir = store.run_dir(&run_id);
    store.create(&record)?;

    let show_progress = !args.quiet && !args.json;
    if show_progress {
        let branch = git_before
            .branch
            .as_deref()
            .map(|branch| format!(", branch {branch}"))
            .unwrap_or_default();
        eprintln!(
            "Team · project \"{}\" ({}){} · steps: {}",
            record.project.name,
            display_path(&project),
            branch,
            total
        );
        if let Some(base) = &base_commit {
            eprintln!(
                "Mode: parallel (up to {jobs} concurrent steps), worktree from {} · merge: {}",
                worktree::short_commit(base),
                merge_strategy.as_str()
            );
        }
        eprintln!("Task: {}", short_text(&task, 140));
    }

    let (cancel, watcher) = spawn_ctrl_c_watcher();
    let (events, printer) = if show_progress {
        let (tx, handle) = spawn_event_printer();
        (Some(tx), Some(handle))
    } else {
        (None, None)
    };
    let execution = vynx_engine::Execution {
        project: &project,
        configs: &configs,
        team: Some(&team),
        timeout: args.timeout,
        plain_text: args.plain_text,
        cancel,
        cancel_step: None,
        events,
        isolated: false,
        parallel,
        jobs,
        merge: merge_strategy,
    };
    let result = execution
        .execute(
            &mut record,
            &store,
            &git_before,
            |step| {
                if show_progress {
                    eprintln!(
                        "Step {}/{} · {} · {} · {}",
                        step.index,
                        total,
                        step.role,
                        step.agent.title(),
                        step.access
                    );
                }
                if !args.json {
                    print_access_warning(
                        step.access,
                        &format!("step {}/{} ({})", step.index, total, step.role),
                    );
                }
            },
            |_| {},
        )
        .await;
    watcher.abort();
    if let Some(handle) = printer {
        let _ = handle.await;
    }
    result?;
    if parallel {
        prune_worktrees_quietly(&store);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&record)?);
    } else {
        print_team_report(&record);
        print_summary(&record, &run_dir, true);
    }

    Ok(exit_code_for(record.status))
}

// ---------------------------------------------------------------------------
// quota
// ---------------------------------------------------------------------------

async fn cmd_quota(args: DoctorArgs) -> Result<i32, VynxError> {
    let project = args.project.as_deref().map(canonical_project).transpose()?;
    let configs = configs_for_optional_project(project.as_deref())?;
    let codex_cfg = provider_cfg(&configs, ProviderId::Codex);
    let antigravity_cfg = provider_cfg(&configs, ProviderId::Antigravity);
    let (codex, antigravity) = tokio::join!(
        fetch_quota(ProviderId::Codex, &codex_cfg),
        fetch_quota(ProviderId::Antigravity, &antigravity_cfg),
    );
    let results = [
        (ProviderId::Codex, codex),
        (ProviderId::Antigravity, antigravity),
    ];
    let any_ok = results.iter().any(|(_, res)| res.is_ok());

    if args.json {
        let items: Vec<serde_json::Value> = results
            .into_iter()
            .map(|(provider, res)| match res {
                Ok(report) => serde_json::json!({
                    "provider": provider,
                    "available": true,
                    "report": report,
                }),
                Err(err) => serde_json::json!({
                    "provider": provider,
                    "available": false,
                    "error": err,
                }),
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(if any_ok { 0 } else { 1 });
    }

    println!("VYNX quota — remaining account limits via official CLIs");
    if let Some(project) = &project {
        println!("Project: {}", display_path(project));
    }
    println!();
    for (provider, res) in results {
        match res {
            Ok(report) => {
                let header = match &report.plan {
                    Some(plan) => format!("[ok] {} ({plan})", provider.title()),
                    None => format!("[ok] {}", provider.title()),
                };
                println!("{header}");
                for window in &report.windows {
                    println!("     {}", window.format_summary(report.fetched_at));
                }
                if let Some(note) = &report.note {
                    println!("     note: {note}");
                }
            }
            Err(err) => {
                println!("[--] {} — {err}", provider.title());
            }
        }
    }
    println!();
    println!("Note: OpenCode does not expose account quota via its CLI.");
    Ok(if any_ok { 0 } else { 1 })
}

// ---------------------------------------------------------------------------
// config
// ---------------------------------------------------------------------------

fn cmd_config(args: ConfigArgs) -> Result<i32, VynxError> {
    match args.command {
        ConfigCommand::Show(query) => cmd_config_show(query),
        ConfigCommand::Path(query) => cmd_config_path(query),
    }
}

fn cmd_config_path(args: ConfigQueryArgs) -> Result<i32, VynxError> {
    let project = canonical_project(&args.project)?;
    let global_path = global_config_path();
    let proj_path = project_config_path(&project);
    let global_exists = global_path.is_file();
    let project_exists = proj_path.is_file();

    if args.json {
        let payload = serde_json::json!({
            "global": {
                "path": display_path(&global_path),
                "exists": global_exists,
            },
            "project": {
                "path": display_path(&proj_path),
                "exists": project_exists,
            },
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(0);
    }

    println!(
        "Global config:  {} ({})",
        display_path(&global_path),
        if global_exists { "exists" } else { "missing" }
    );
    println!(
        "Project config: {} ({})",
        display_path(&proj_path),
        if project_exists { "exists" } else { "missing" }
    );
    Ok(0)
}

fn cmd_config_show(args: ConfigQueryArgs) -> Result<i32, VynxError> {
    let project = canonical_project(&args.project)?;
    let global_path = global_config_path();
    let proj_path = project_config_path(&project);
    let (project_cfg, configs) = load_configs(&project)?;
    let name = project_name(&project, &project_cfg);
    let default_access = project_cfg.default_access.unwrap_or(AccessMode::ReadOnly);
    let team = project_cfg.effective_team();

    if args.json {
        let payload = serde_json::json!({
            "project": {
                "name": name,
                "path": display_path(&project),
                "config_path": display_path(&proj_path),
                "config_exists": proj_path.is_file(),
            },
            "global_config_path": display_path(&global_path),
            "global_config_exists": global_path.is_file(),
            "default_access": default_access,
            "providers": configs,
            "team": team,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(0);
    }

    println!("VYNX effective configuration");
    println!("Project: \"{name}\" ({})", display_path(&project));
    println!(
        "Global:  {} ({})",
        display_path(&global_path),
        if global_path.is_file() {
            "loaded"
        } else {
            "default"
        }
    );
    println!(
        "Local:   {} ({})",
        display_path(&proj_path),
        if proj_path.is_file() {
            "loaded"
        } else {
            "default"
        }
    );
    println!("Default access: {}", default_access.label());
    println!();
    println!("Providers:");
    for provider in ProviderId::ALL {
        let cfg = provider_cfg(&configs, provider);
        let binary = cfg
            .binary
            .as_deref()
            .unwrap_or_else(|| provider.default_program());
        let model = cfg.model.as_deref().unwrap_or("CLI default");
        let timeout = cfg
            .timeout_secs
            .unwrap_or(vynx_agents::DEFAULT_STEP_TIMEOUT_SECS);
        let extra = if cfg.extra_args.is_empty() {
            String::new()
        } else {
            format!(" · extra_args: {}", cfg.extra_args.join(" "))
        };
        println!(
            "  {:<11} binary: {} · model: {} · timeout: {}s{}",
            provider.title(),
            binary,
            model,
            timeout,
            extra
        );
    }
    println!();
    println!("Team ({} steps):", team.len());
    for (idx, step) in team.iter().enumerate() {
        println!(
            "  {}. {} · {} · {}",
            idx + 1,
            step.effective_name(),
            step.agent.title(),
            step.effective_access().label()
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// history
// ---------------------------------------------------------------------------

fn cmd_history(args: HistoryArgs) -> Result<i32, VynxError> {
    match args.command {
        Some(HistoryCommand::Show(show)) => cmd_history_show(show),
        Some(HistoryCommand::Delete(del)) => cmd_history_delete(del),
        Some(HistoryCommand::Export(exp)) => cmd_history_export(exp),
        Some(HistoryCommand::Prune(prune)) => cmd_history_prune(prune),
        None => cmd_history_list(args.list),
    }
}

fn cmd_history_prune(args: HistoryPruneArgs) -> Result<i32, VynxError> {
    let store = RunStore::from_env();
    let deleted = store.prune(args.keep)?;
    if args.json {
        let payload = serde_json::json!({
            "kept": args.keep,
            "deleted": deleted,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else if deleted.is_empty() {
        println!("Nothing to prune (keeping up to {} runs).", args.keep);
    } else {
        println!(
            "Pruned {} old run(s) (kept newest {}).",
            deleted.len(),
            args.keep
        );
    }
    Ok(0)
}

fn cmd_history_export(args: HistoryExportArgs) -> Result<i32, VynxError> {
    let store = RunStore::from_env();
    let record = store.load(&args.id)?;
    let markdown = render_run_markdown(&record);
    if let Some(output) = &args.output {
        if let Some(parent) = output.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(output, markdown)?;
        println!("Exported run {} to {}", record.id, display_path(output));
    } else {
        print!("{markdown}");
    }
    Ok(0)
}

fn render_run_markdown(record: &RunRecord) -> String {
    let duration = record
        .duration_ms
        .map(format_duration)
        .unwrap_or_else(|| "—".to_string());
    let mut out = format!(
        "# VYNX Run `{}`\n\n- **Status:** {}\n- **Mode:** {}\n- **Project:** `{}` (`{}`)\n- **Started:** `{}`\n- **Duration:** {}\n",
        record.id,
        record.status.label(),
        run_mode_label(record),
        record.project.name,
        record.project.path,
        record.started_at,
        duration
    );
    if let Some(branch) = &record.git_branch {
        out.push_str(&format!("- **Git branch:** `{branch}`\n"));
    }
    if let Some(err) = &record.error {
        out.push_str(&format!("- **Error:** {err}\n"));
    }
    out.push_str(&format!("\n## Task\n\n{}\n", record.task));

    for step in &record.steps {
        let step_dur = step
            .duration_ms
            .map(format_duration)
            .unwrap_or_else(|| "—".to_string());
        out.push_str(&format!(
            "\n## Step {}. {} · {} (`{}`)\n\n- **Status:** {} ({step_dur})\n",
            step.index,
            step.role,
            step.agent.title(),
            step.access.label(),
            step.status.label()
        ));
        if let Some(usage) = step.usage.as_ref().and_then(|u| u.summary()) {
            out.push_str(&format!("- **Tokens:** {usage}\n"));
        }
        if let Some(resp) = &step.final_response {
            out.push_str(&format!("\n### Response\n\n{resp}\n"));
        }
        if let Some(err) = &step.error {
            out.push_str(&format!("\n### Error\n\n{err}\n"));
        }
        if let Some(hint) = &step.hint {
            out.push_str(&format!("\n> Hint: {hint}\n"));
        }
        if let Some(diff) = &step.diff
            && !diff.trim().is_empty()
        {
            out.push_str(&format!("\n### Diff\n\n```diff\n{diff}\n```\n"));
        }
    }

    if let Some(merge) = &record.merge {
        out.push_str("\n## Merge\n\n");
        for line in worktree::merge_report_lines(merge) {
            out.push_str(&format!("- {line}\n"));
        }
    }
    if let Some(changes) = &record.changes
        && !changes.is_empty()
    {
        out.push_str("\n## Modified Files\n\n");
        for change in changes {
            out.push_str(&format!("- `{}` `{}`\n", change.status, change.path));
        }
    }
    out
}

fn cmd_history_delete(args: HistoryDeleteArgs) -> Result<i32, VynxError> {
    let store = RunStore::from_env();
    store.delete(&args.id)?;
    if args.json {
        let payload = serde_json::json!({
            "deleted": args.id,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!("Deleted run {}", args.id);
    }
    Ok(0)
}

fn cmd_history_list(args: HistoryListArgs) -> Result<i32, VynxError> {
    let store = RunStore::from_env();
    let mut records = store.list()?;
    let total_all = records.len();

    if let Some(project) = &args.project {
        let canonical = canonical_project(project)?;
        let expected = canonical.to_string_lossy().into_owned();
        records.retain(|record| record.project.path == expected);
    }
    if let Some(status) = args.status {
        let target: RunStatus = status.into();
        records.retain(|record| record.status == target);
    }
    if let Some(query) = args
        .search
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let needle = query.to_ascii_lowercase();
        records.retain(|record| {
            record.task.to_ascii_lowercase().contains(&needle)
                || record.id.to_ascii_lowercase().contains(&needle)
        });
    }
    if let Some(status) = args.status {
        let target: RunStatus = status.into();
        records.retain(|record| record.status == target);
    }
    if let Some(query) = args
        .search
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let needle = query.to_ascii_lowercase();
        records.retain(|record| {
            record.task.to_ascii_lowercase().contains(&needle)
                || record.id.to_ascii_lowercase().contains(&needle)
        });
    }
    let total = records.len();
    records.truncate(args.limit);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&records)?);
        return Ok(0);
    }

    if records.is_empty() {
        if total_all == 0 {
            println!("Run history is empty.");
        } else {
            println!("No runs matched the filter.");
        }
        return Ok(0);
    }

    println!("Run history (showing {}, total {total}):", records.len());
    for record in &records {
        println!(
            "{}  {}  {:<10}  {:<18}  {} — {}",
            record.id,
            format_timestamp(&record.started_at),
            record.status.label(),
            run_mode_label(record),
            record.project.name,
            short_text(&record.task, 60)
        );
    }
    println!();
    println!("Details: vynx history show <ID>");
    Ok(0)
}

fn cmd_history_show(args: HistoryShowArgs) -> Result<i32, VynxError> {
    let store = RunStore::from_env();
    let record = store.load(&args.id)?;
    let run_dir = store.run_dir(&args.id);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&record)?);
        return Ok(0);
    }

    if args.final_only {
        if let Some(text) = record.last_final_response() {
            println!("{text}");
        }
        return Ok(0);
    }

    let branch = record
        .git_branch
        .as_deref()
        .map(|branch| format!(", branch {branch}"))
        .unwrap_or_default();
    let duration = record
        .duration_ms
        .map(format_duration)
        .unwrap_or_else(|| "—".to_string());

    println!("Run {}", record.id);
    println!(
        "Project: \"{}\" ({}){}",
        record.project.name, record.project.path, branch
    );
    println!(
        "Kind: {} · status: {} · duration: {} · started: {}",
        run_mode_label(&record),
        record.status.label(),
        duration,
        format_timestamp(&record.started_at)
    );
    if let Some(base) = &record.base_commit {
        println!(
            "Worktree: {} · base {}",
            if record.parallel {
                "parallel steps in separate worktrees"
            } else {
                "isolated copy"
            },
            worktree::short_commit(base)
        );
    }
    if let Some(error) = &record.error {
        println!("Reason: {}", short_text(error, 600));
    }
    println!();
    println!("Task:");
    for line in record.task.lines() {
        println!("  {line}");
    }

    println!();
    println!("Steps:");
    for step in &record.steps {
        let model = step
            .model
            .as_deref()
            .map(|model| format!(" · model {model}"))
            .unwrap_or_default();
        let duration = step
            .duration_ms
            .map(|ms| format!(" · {}", format_duration(ms)))
            .unwrap_or_default();
        println!(
            "  {} {}. {} · {} · {} · {}{}{}{}",
            status_badge(step.status),
            step.index,
            step.role,
            step.agent,
            step.access,
            step.status.label(),
            model,
            duration,
            usage_suffix(step.usage.as_ref())
        );
        if let Some(error) = &step.error {
            println!("     error: {}", short_text(error, 400));
        }
        if let Some(hint) = &step.hint {
            println!("     hint: {hint}");
        }
        if let Some(branch) = &step.worktree_branch {
            let commit = step
                .commit
                .as_deref()
                .map(|commit| format!(" · commit {}", worktree::short_commit(commit)))
                .unwrap_or_else(|| " · no changes".to_string());
            println!("     branch: {branch}{commit}");
        }
        if let Some(path) = &step.worktree_path {
            println!("     worktree: {path}");
        }
        if let Some(changes) = &step.changes
            && !changes.is_empty()
        {
            let files: Vec<String> = changes
                .iter()
                .map(|change| format!("{} {}", change.status, change.path))
                .collect();
            println!("     step changes: {}", files.join(", "));
        }
        if let Some(conflict) = record
            .merge
            .as_ref()
            .and_then(|report| report.steps.iter().find(|s| s.step_index == step.index))
            && !conflict.conflicts.is_empty()
        {
            println!("     conflicts: {}", conflict.conflicts.join(", "));
        }
    }

    if let Some(merge) = &record.merge {
        println!();
        for line in worktree::merge_report_lines(merge) {
            println!("{line}");
        }
    }

    println!();
    for line in changes_lines(&record.changes) {
        println!("{line}");
    }

    if args.diff {
        let mut printed_diff = false;
        for step in &record.steps {
            let Some(diff) = step.diff.as_deref().filter(|text| !text.trim().is_empty()) else {
                continue;
            };
            if !printed_diff {
                println!();
                println!("Step diffs:");
                printed_diff = true;
            }
            println!();
            println!(
                "### Step {} · {} · {}",
                step.index,
                step.role,
                step.agent.title()
            );
            println!();
            println!("{diff}");
        }
        if !printed_diff {
            println!();
            println!("No saved step diffs.");
        }
    }

    println!();
    let mut printed_responses = false;
    for step in &record.steps {
        let Some(response) = step
            .final_response
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        if !printed_responses {
            println!("Responses:");
            printed_responses = true;
        }
        println!();
        println!(
            "### Step {} · {} · {}",
            step.index,
            step.role,
            step.agent.title()
        );
        println!();
        println!("{response}");
    }
    if !printed_responses {
        println!("No responses.");
    }

    println!();
    println!("Logs and run record: {}", display_path(&run_dir));
    Ok(0)
}

// ---------------------------------------------------------------------------
// worktrees — clean up orphaned copies
// ---------------------------------------------------------------------------

fn cmd_worktrees(args: WorktreesArgs) -> Result<i32, VynxError> {
    match args.command {
        WorktreesCommand::Prune(prune) => {
            let store = RunStore::from_env();
            let root = worktree::worktrees_root();
            let report = worktree::prune_orphans(&store, &root, None)?;
            if prune.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "root": root.to_string_lossy(),
                        "removed": report
                            .removed
                            .iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect::<Vec<_>>(),
                        "removed_branches": report.removed_branches,
                        "pruned_repos": report
                            .pruned_repos
                            .iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect::<Vec<_>>(),
                        "errors": report.errors,
                    }))?
                );
            } else {
                println!("Worktree root: {}", display_path(&root));
                if report.removed.is_empty() && report.errors.is_empty() {
                    println!("No orphaned worktrees.");
                } else {
                    for path in &report.removed {
                        println!("Removed worktree: {}", display_path(path));
                    }
                    for branch in &report.removed_branches {
                        println!("Removed branch: {branch}");
                    }
                    for error in &report.errors {
                        println!("Error: {error}");
                    }
                }
            }
            Ok(if report.errors.is_empty() { 0 } else { 1 })
        }
    }
}

// ---------------------------------------------------------------------------
// trust — local project configuration trust
// ---------------------------------------------------------------------------

fn cmd_trust(args: TrustArgs) -> Result<i32, VynxError> {
    let store_path = trust::trust_store_path();
    let mut store = trust::load_trust_store(&store_path)?;

    if args.list {
        if args.json {
            let items: Vec<serde_json::Value> = store
                .projects
                .iter()
                .map(|(path, record)| {
                    serde_json::json!({
                        "path": path,
                        "trusted_at": record.trusted_at,
                        "fingerprint": record.fingerprint,
                        "permissions": record.permissions,
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&items)?);
        } else if store.projects.is_empty() {
            println!("Trusted projects list is empty.");
        } else {
            println!("Trusted projects ({}):", store.projects.len());
            for (path, record) in &store.projects {
                println!("  {path}");
                println!("    trusted at: {}", record.trusted_at);
                for line in &record.permissions {
                    println!("    - {line}");
                }
            }
        }
        return Ok(0);
    }

    let project = canonical_project(&args.project)?;
    let config = load_project_config(&project)?;
    let permissions = trust::requested_permissions(&config);
    let requires_trust = !permissions.is_empty();
    let path_text = display_path(&project);
    let config_path = display_path(&project_config_path(&project));

    if args.revoke {
        let revoked = trust::revoke_trust(&mut store, &project);
        if revoked {
            trust::save_trust_store(&store_path, &store)?;
        }
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "project": path_text,
                    "revoked": revoked,
                }))?
            );
        } else if revoked {
            println!("Trust revoked for project: {path_text}");
        } else {
            println!("Project was not in the trusted list: {path_text}");
        }
        return Ok(0);
    }

    if args.grant {
        let record = trust::grant_trust(&mut store, &project, &config);
        trust::save_trust_store(&store_path, &store)?;
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "project": path_text,
                    "state": "trusted",
                    "trusted": true,
                    "allowed": true,
                    "requires_trust": requires_trust,
                    "trusted_at": record.trusted_at,
                    "fingerprint": record.fingerprint,
                    "permissions": record.permissions,
                }))?
            );
        } else {
            println!("Trust granted: {path_text}");
            if record.permissions.is_empty() {
                println!("No elevated permissions in local config — trust is not required.");
            } else {
                println!("Approved permissions:");
                for line in &record.permissions {
                    println!("  - {line}");
                }
            }
        }
        return Ok(0);
    }

    let state = trust::evaluate_trust(&project, &config, &store);
    let trusted = matches!(state, trust::TrustState::Trusted { .. });
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "project": path_text,
                "config": config_path,
                "state": state.as_str(),
                "trusted": trusted,
                "allowed": state.allowed(),
                "requires_trust": requires_trust,
                "permissions": permissions,
                "added": state.added(),
                "removed": state.removed(),
                "trusted_at": state.record().map(|record| record.trusted_at.clone()),
            }))?
        );
        return Ok(0);
    }

    println!("Project: {path_text}");
    println!("Config: {config_path}");
    let state_label = match &state {
        trust::TrustState::NotRequired => "trust not required (no elevated permissions)",
        trust::TrustState::Trusted { .. } => "trusted",
        trust::TrustState::Untrusted => "untrusted",
        trust::TrustState::Changed { .. } => "permissions changed since approval",
    };
    println!("Trust status: {state_label}");
    if let Some(record) = state.record() {
        println!("Approved at: {}", record.trusted_at);
    }
    if permissions.is_empty() {
        println!("Local config permissions: none elevated.");
    } else {
        println!("Local config permissions:");
        for line in &permissions {
            println!("  - {line}");
        }
    }
    match &state {
        trust::TrustState::NotRequired | trust::TrustState::Trusted { .. } => {}
        trust::TrustState::Untrusted => {
            println!("Project is not trusted. Review permissions and approve:");
            println!("  vynx trust --project \"{path_text}\" --grant");
        }
        trust::TrustState::Changed { added, removed, .. } => {
            if !added.is_empty() {
                println!("Added:");
                for line in added {
                    println!("  + {line}");
                }
            }
            if !removed.is_empty() {
                println!("Removed:");
                for line in removed {
                    println!("  - {line}");
                }
            }
            println!("Approve updated permissions:");
            println!("  vynx trust --project \"{path_text}\" --grant");
        }
    }
    Ok(0)
}

fn cmd_mcp(args: McpArgs) -> Result<i32, VynxError> {
    use vynx_core::mcp::{
        McpServerConfig, McpTransport, global_mcp_path, load_mcp_file, load_merged_mcp,
        project_mcp_path, save_mcp_file, validate_server_name,
    };

    match args.command {
        McpCommand::List { project, json } => {
            let project = canonical_project(&project)?;
            let merged = load_merged_mcp(&project)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&merged)?);
                return Ok(0);
            }
            if merged.servers.is_empty() {
                println!(
                    "No MCP servers configured. Add one with `vynx mcp add <name> --command <cmd>`."
                );
                return Ok(0);
            }
            println!("MCP servers ({}):", merged.servers.len());
            for (name, cfg) in &merged.servers {
                let state = if cfg.enabled { "on " } else { "off" };
                let target = match &cfg.transport {
                    McpTransport::Stdio { command, args, .. } => {
                        if args.is_empty() {
                            format!("stdio: {command}")
                        } else {
                            format!("stdio: {command} {}", args.join(" "))
                        }
                    }
                    McpTransport::Http { url, .. } => format!("http: {url}"),
                };
                println!("  [{state}] {name} — {target}");
            }
            Ok(0)
        }
        McpCommand::Add {
            name,
            command,
            args: srv_args,
            env_keys,
            url,
            description,
            global,
            project,
        } => {
            validate_server_name(&name)?;
            let transport = match (command, url) {
                (Some(cmd), None) => McpTransport::Stdio {
                    command: cmd,
                    args: srv_args,
                    env_keys,
                },
                (None, Some(url)) => McpTransport::Http {
                    url,
                    header_env_keys: env_keys,
                },
                _ => {
                    return Err(VynxError::message(
                        "specify either --command <CMD> (stdio) or --url <URL> (http)",
                    ));
                }
            };
            let path = if global {
                global_mcp_path()
            } else {
                project_mcp_path(&canonical_project(&project)?)
            };
            let mut cfg = load_mcp_file(&path)?;
            cfg.servers.insert(
                name.clone(),
                McpServerConfig {
                    enabled: true,
                    description,
                    transport,
                },
            );
            save_mcp_file(&path, &cfg)?;
            println!("Saved MCP server '{name}' in {}", display_path(&path));
            Ok(0)
        }
        McpCommand::Remove {
            name,
            global,
            project,
        } => {
            let path = if global {
                global_mcp_path()
            } else {
                project_mcp_path(&canonical_project(&project)?)
            };
            let mut cfg = load_mcp_file(&path)?;
            if cfg.servers.remove(&name).is_none() {
                return Err(VynxError::message(format!(
                    "MCP server '{name}' not found in {}",
                    display_path(&path)
                )));
            }
            save_mcp_file(&path, &cfg)?;
            println!("Removed MCP server '{name}' from {}", display_path(&path));
            Ok(0)
        }
        McpCommand::Enable {
            name,
            global,
            project,
        } => set_mcp_enabled(&name, global, &project, true),
        McpCommand::Disable {
            name,
            global,
            project,
        } => set_mcp_enabled(&name, global, &project, false),
        McpCommand::Export { project } => {
            let project = canonical_project(&project)?;
            let merged = load_merged_mcp(&project)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&merged.export_standard_json())?
            );
            Ok(0)
        }
    }
}

fn set_mcp_enabled(
    name: &str,
    global: bool,
    project: &Path,
    enable: bool,
) -> Result<i32, VynxError> {
    use vynx_core::mcp::{global_mcp_path, load_mcp_file, project_mcp_path, save_mcp_file};

    let path = if global {
        global_mcp_path()
    } else {
        project_mcp_path(&canonical_project(project)?)
    };
    let mut cfg = load_mcp_file(&path)?;
    let Some(server) = cfg.servers.get_mut(name) else {
        return Err(VynxError::message(format!(
            "MCP server '{name}' not found in {}",
            display_path(&path)
        )));
    };
    server.enabled = enable;
    save_mcp_file(&path, &cfg)?;
    println!(
        "{} MCP server '{name}'",
        if enable { "Enabled" } else { "Disabled" }
    );
    Ok(0)
}

fn cmd_skills(args: SkillsArgs) -> Result<i32, VynxError> {
    use vynx_core::skills::{
        discover_skills, global_skills_dir, project_skills_dir, remove_skill, write_skill,
    };

    match args.command {
        SkillsCommand::List { project, json } => {
            let project = canonical_project(&project)?;
            let skills = discover_skills(&project);
            if json {
                println!("{}", serde_json::to_string_pretty(&skills)?);
                return Ok(0);
            }
            if skills.is_empty() {
                println!(
                    "No skills found. Create one with `vynx skills add <name> --description <text>`."
                );
                return Ok(0);
            }
            println!("Skills ({}):", skills.len());
            for s in &skills {
                println!(
                    "  [{}] {} — {}",
                    s.scope.as_str(),
                    s.name,
                    if s.description.is_empty() {
                        "(no description)"
                    } else {
                        &s.description
                    }
                );
            }
            Ok(0)
        }
        SkillsCommand::Add {
            name,
            description,
            body,
            global,
            project,
        } => {
            let dir = if global {
                global_skills_dir()
            } else {
                project_skills_dir(&canonical_project(&project)?)
            };
            let path = write_skill(&dir, &name, &description, &body)?;
            println!("Created skill '{name}' at {}", display_path(&path));
            Ok(0)
        }
        SkillsCommand::Show { name, project } => {
            let project = canonical_project(&project)?;
            let skills = discover_skills(&project);
            let Some(skill) = skills.into_iter().find(|s| s.name == name) else {
                return Err(VynxError::message(format!("skill '{name}' not found")));
            };
            println!(
                "# {} [{}]\n{}\n\n{}",
                skill.name,
                skill.scope.as_str(),
                skill.description,
                skill.body
            );
            Ok(0)
        }
        SkillsCommand::Remove {
            name,
            global,
            project,
        } => {
            let dir = if global {
                global_skills_dir()
            } else {
                project_skills_dir(&canonical_project(&project)?)
            };
            remove_skill(&dir, &name)?;
            println!("Removed skill '{name}' from {}", display_path(&dir));
            Ok(0)
        }
    }
}

fn cmd_connectors(args: ConnectorsArgs) -> Result<i32, VynxError> {
    use vynx_core::connectors::{
        ConnectorConfig, ConnectorKind, global_connectors_path, load_connectors_file,
        load_merged_connectors, project_connectors_path, save_connectors_file,
        validate_connector_name,
    };

    match args.command {
        ConnectorsCommand::List { project, json } => {
            let project = canonical_project(&project)?;
            let merged = load_merged_connectors(&project)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&merged)?);
                return Ok(0);
            }
            if merged.connectors.is_empty() {
                println!(
                    "No connectors configured. Add one with `vynx connectors add <name> --kind github`."
                );
                return Ok(0);
            }
            println!("Connectors ({}):", merged.connectors.len());
            for (name, cfg) in &merged.connectors {
                let state = if cfg.enabled { "on " } else { "off" };
                let env_state = if cfg.env_is_set() {
                    "env ok"
                } else {
                    "env missing"
                };
                println!(
                    "  [{state}] {name} ({}) · ${} [{env_state}]",
                    cfg.kind.as_str(),
                    cfg.env_var
                );
            }
            Ok(0)
        }
        ConnectorsCommand::Add {
            name,
            kind,
            env_var,
            endpoint,
            description,
            global,
            project,
        } => {
            validate_connector_name(&name)?;
            let parsed_kind = kind.parse::<ConnectorKind>().map_err(VynxError::message)?;
            let env_var = env_var.unwrap_or_else(|| parsed_kind.default_env_var().to_string());
            let path = if global {
                global_connectors_path()
            } else {
                project_connectors_path(&canonical_project(&project)?)
            };
            let mut file = load_connectors_file(&path)?;
            file.connectors.insert(
                name.clone(),
                ConnectorConfig {
                    kind: parsed_kind,
                    enabled: true,
                    endpoint,
                    env_var: env_var.clone(),
                    description,
                },
            );
            save_connectors_file(&path, &file)?;
            println!(
                "Saved connector '{name}' ({}, env ${env_var}) in {}",
                parsed_kind.as_str(),
                display_path(&path)
            );
            Ok(0)
        }
        ConnectorsCommand::Remove {
            name,
            global,
            project,
        } => {
            let path = if global {
                global_connectors_path()
            } else {
                project_connectors_path(&canonical_project(&project)?)
            };
            let mut file = load_connectors_file(&path)?;
            if file.connectors.remove(&name).is_none() {
                return Err(VynxError::message(format!(
                    "connector '{name}' not found in {}",
                    display_path(&path)
                )));
            }
            save_connectors_file(&path, &file)?;
            println!("Removed connector '{name}' from {}", display_path(&path));
            Ok(0)
        }
        ConnectorsCommand::Check { project, json } => {
            let project = canonical_project(&project)?;
            let merged = load_merged_connectors(&project)?;
            let mut all_ok = true;
            let mut report = Vec::new();
            for (name, cfg) in &merged.connectors {
                if !cfg.enabled {
                    continue;
                }
                let ready = cfg.env_is_set();
                if !ready {
                    all_ok = false;
                }
                report.push(serde_json::json!({
                    "name": name,
                    "kind": cfg.kind.as_str(),
                    "env_var": cfg.env_var,
                    "ready": ready,
                }));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.is_empty() {
                println!("No enabled connectors to check.");
            } else {
                for item in &report {
                    let mark = if item["ready"].as_bool().unwrap_or(false) {
                        "[ok]"
                    } else {
                        "[--]"
                    };
                    println!(
                        "  {mark} {} ({}) · ${}",
                        item["name"].as_str().unwrap_or(""),
                        item["kind"].as_str().unwrap_or(""),
                        item["env_var"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(if all_ok { 0 } else { 1 })
        }
    }
}

async fn cmd_update(args: UpdateArgs) -> Result<i32, VynxError> {
    let check = vynx_agents::check_latest_release()
        .await
        .map_err(VynxError::message)?;
    let Some(info) = check else {
        if args.json {
            println!(
                "{}",
                serde_json::json!({
                    "up_to_date": true,
                    "current_version": vynx_core::VYNX_VERSION,
                })
            );
        } else {
            println!("VYNX {} is up to date.", vynx_core::VYNX_VERSION);
        }
        return Ok(0);
    };

    if args.download {
        let saved = vynx_agents::download_release(&info)
            .await
            .map_err(VynxError::message)?;
        if args.json {
            println!(
                "{}",
                serde_json::json!({
                    "up_to_date": false,
                    "update": info,
                    "downloaded_to": saved,
                })
            );
        } else {
            println!(
                "Downloaded VYNX {} to {}",
                info.latest_version,
                display_path(&saved)
            );
        }
        return Ok(0);
    }

    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "up_to_date": false,
                "update": info,
            })
        );
    } else {
        println!(
            "Update available: VYNX {} -> {} ({})",
            info.current_version, info.latest_version, info.release_url
        );
        if !info.notes_summary.is_empty() {
            println!("  {}", info.notes_summary);
        }
        println!("Run `vynx update --download` to download the release archive.");
    }
    Ok(0)
}
