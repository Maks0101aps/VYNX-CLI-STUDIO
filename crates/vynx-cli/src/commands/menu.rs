//! Line-oriented UI for CMD and Bash. EOF always cancels.
use super::*;
use std::io::{self, Write};

fn ask(label: &str) -> Result<String, VynxError> {
    print!("  {label}  > ");
    io::stdout().flush()?;
    let mut input = String::new();
    if io::stdin().read_line(&mut input)? == 0 {
        return Ok(String::new());
    }
    Ok(input.trim().to_owned())
}

fn provider_to_arg(provider: ProviderId) -> AgentArg {
    match provider {
        ProviderId::Codex => AgentArg::Codex,
        ProviderId::Antigravity => AgentArg::Antigravity,
        ProviderId::Opencode => AgentArg::Opencode,
        ProviderId::Claude => AgentArg::Claude,
        ProviderId::Workbuddy => AgentArg::Workbuddy,
        ProviderId::Zcode => AgentArg::Zcode,
        ProviderId::Kimi => AgentArg::Kimi,
        ProviderId::Qwen => AgentArg::Qwen,
        ProviderId::Copilot => AgentArg::Copilot,
        ProviderId::Aider => AgentArg::Aider,
        ProviderId::Cline => AgentArg::Cline,
        ProviderId::Goose => AgentArg::Goose,
        ProviderId::Vibe => AgentArg::Vibe,
        ProviderId::Roo => AgentArg::Roo,
        ProviderId::Kilo => AgentArg::Kilo,
    }
}

fn choose() -> Result<Option<AgentArg>, VynxError> {
    let items: Vec<String> = ProviderId::ALL
        .iter()
        .enumerate()
        .map(|(i, p)| format!("{}  {}", i + 1, p.title()))
        .collect();
    println!("  {}", items.join("    "));
    let raw = ask("Agent (Enter to go back)")?;
    if raw.is_empty() {
        return Ok(None);
    }
    let max = ProviderId::ALL.len();
    let idx = raw
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .filter(|i| *i < max)
        .ok_or_else(|| VynxError::message(format!("Choose a number from 1 to {max}")))?;
    Ok(Some(provider_to_arg(ProviderId::ALL[idx])))
}

fn input(task: String) -> TaskInput {
    TaskInput {
        task: Some(task),
        prompt: None,
        task_file: None,
    }
}

fn interactive() -> Result<(), VynxError> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(VynxError::message(
            "An interactive terminal is required. List commands: vynx --help",
        ));
    }
    Ok(())
}

pub(crate) async fn setup(path: &Path) -> Result<i32, VynxError> {
    interactive()?;
    let project = canonical_project(path)?;
    let file = project_config_path(&project);
    let original = if file.exists() {
        Some(std::fs::read(&file)?)
    } else {
        None
    };
    let mut cfg = if original.is_some() {
        load_project_config(&project)?
    } else {
        ProjectConfig::template()
    };
    println!("\n  Project setup  ·  {}", display_path(&project));
    println!("  Press Enter to keep the current value. Enter '-' to reset the model.");
    for id in ProviderId::ALL {
        let provider = cfg.providers.entry(id).or_default();
        let model = ask(&format!(
            "{} · model [{}]",
            id.title(),
            provider.model.as_deref().unwrap_or("default")
        ))?;
        match model.as_str() {
            "" => (),
            "-" => provider.model = None,
            _ => provider.model = Some(model),
        }
    }
    let mut team = cfg.effective_team();
    for step in &mut team {
        println!(
            "\n  {}  ·  {}  ·  {}",
            step.effective_name(),
            step.agent,
            step.effective_access()
        );
        if let Some(agent) = choose()? {
            step.agent = agent.into();
        }
    }
    cfg.team = Some(team);
    cfg.validate(&file)?;
    for permission in trust::requested_permissions(&cfg) {
        println!("  Requires trust · {permission}");
    }
    println!("  File  {}", display_path(&file));
    if ask("Save? [y/N]")?.eq_ignore_ascii_case("y") {
        if std::fs::read(&file).ok() != original {
            return Err(VynxError::message(
                "Configuration changed on disk. Reopen setup",
            ));
        }
        save_project_config(&project, &cfg)?;
        println!("  Saved. Review permissions with: vynx trust.");
    }
    Ok(0)
}

async fn action(key: &str, project: PathBuf) -> Result<i32, VynxError> {
    match key {
        "1" | "8" => {
            let Some(agent) = choose()? else { return Ok(0) };
            let (task, access) = if key == "8" {
                println!(
                    "  This check will send one request to the selected agent in this project."
                );
                if !ask("Use quota? [y/N]")?.eq_ignore_ascii_case("y") {
                    return Ok(0);
                }
                (
                    "Reply with OK only. Do not use tools or read files.".to_string(),
                    AccessArg::ReadOnly,
                )
            } else {
                let task = ask("Task")?;
                if task.is_empty() {
                    return Ok(0);
                }
                let access = match ask("1 Read-only [Enter]    2 Workspace write")?.as_str() {
                    "1" | "" => AccessArg::ReadOnly,
                    "2" => AccessArg::WorkspaceWrite,
                    _ => return Err(VynxError::message("Choose 1 or 2")),
                };
                (task, access)
            };
            cmd_run(RunArgs {
                agent,
                project,
                input: input(task),
                access: Some(access),
                model: None,
                timeout: None,
                plain_text: false,
                json: false,
                quiet: false,
                isolated: false,
                continue_run: None,
                merge: None,
            })
            .await
        }
        "2" => {
            let mut args = TeamRunArgs {
                project,
                input: input(String::new()),
                plan: true,
                timeout: None,
                plain_text: false,
                parallel: false,
                jobs: None,
                merge: None,
                json: false,
                quiet: false,
            };
            let (cfg, configs) = load_configs(&args.project)?;
            for step in cfg.effective_team() {
                let model = provider_cfg(&configs, step.agent).model;
                println!(
                    "  {}  ·  {}  ·  {}  ·  {}",
                    step.effective_name(),
                    step.agent,
                    model.as_deref().unwrap_or("auto"),
                    step.effective_access()
                );
            }
            let task = ask("Team task (Enter to cancel)")?;
            if task.is_empty() || !ask("Run pipeline? [y/N]")?.eq_ignore_ascii_case("y") {
                return Ok(0);
            }
            args.input = input(task);
            args.plan = false;
            cmd_team_run(args).await
        }
        "3" => {
            cmd_doctor(DoctorArgs {
                project: Some(project),
                json: false,
            })
            .await
        }
        "4" => setup(&project).await,
        "5" => {
            cmd_history_list(HistoryListArgs {
                project: Some(project),
                status: None,
                search: None,
                limit: 10,
                json: false,
            })?;
            let id = ask("Run ID (Enter to go back)")?;
            if id.is_empty() {
                return Ok(0);
            }
            cmd_history_show(HistoryShowArgs {
                id,
                json: false,
                final_only: false,
                diff: false,
            })
        }
        "6" => cmd_trust(TrustArgs {
            project,
            list: false,
            grant: false,
            revoke: false,
            json: false,
        }),
        "7" => usage(&project),
        _ => Err(VynxError::message("Choose a menu item number")),
    }
}

pub(crate) fn usage(path: &Path) -> Result<i32, VynxError> {
    let project = canonical_project(path)?;
    let records = RunStore::from_env().list()?;
    println!("  Agent       Steps      With stats     Input    Output");
    for id in ProviderId::ALL {
        let mut count = 0;
        let mut known = 0;
        let mut incoming = None;
        let mut outgoing = None;
        for step in records
            .iter()
            .filter(|r| Path::new(&r.project.path) == project.as_path())
            .flat_map(|r| &r.steps)
            .filter(|s| s.agent == id && s.started_at.is_some())
        {
            count += 1;
            if let Some(usage) = &step.usage {
                known += 1;
                if let Some(n) = usage.input_tokens {
                    incoming = Some(incoming.unwrap_or(0_u64).saturating_add(n));
                }
                if let Some(n) = usage.output_tokens {
                    outgoing = Some(outgoing.unwrap_or(0_u64).saturating_add(n));
                }
            }
        }
        let fmt = |n: Option<u64>| n.map_or_else(|| "—".to_string(), |n| n.to_string());
        println!(
            "  {:<11} {:>4} {:>15} {:>9} {:>9}",
            id.title(),
            count,
            known,
            fmt(incoming),
            fmt(outgoing)
        );
    }
    println!("  Totals from available history records. Remaining subscription quota is unknown.");
    Ok(0)
}

pub(crate) async fn menu() -> Result<i32, VynxError> {
    interactive()?;
    let mut project = canonical_project(Path::new("."))?;
    loop {
        println!(
            "\n  V Y N X    /    {}    ·    {}",
            env!("CARGO_PKG_VERSION"),
            display_path(&project)
        );
        println!("  ───────────────────────────────────────────────────");
        println!("  1  Single agent        2  Team");
        println!("  3  Diagnostics         4  Models & roles");
        println!("  5  History             6  Project trust");
        println!("  7  Tokens              8  Test access");
        println!("  9  Switch project      0  Exit\n");
        let choice = ask("Choice")?;
        if choice.is_empty() || choice == "0" {
            return Ok(0);
        }
        if choice == "9" {
            let path = ask("Project path")?;
            if !path.is_empty() {
                match canonical_project(Path::new(path.trim_matches('"'))) {
                    Ok(dir) => project = dir,
                    Err(e) => eprintln!("  {e}"),
                }
            }
        } else if let Err(e) = action(&choice, project.clone()).await {
            eprintln!("  {e}");
        }
    }
}
