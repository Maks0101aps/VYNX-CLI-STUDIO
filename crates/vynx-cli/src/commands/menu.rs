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

fn choose() -> Result<Option<AgentArg>, VynxError> {
    println!("  1  Codex      2  Gemini      3  OpenCode");
    Ok(match ask("Агент (Enter для возврата)")?.as_str() {
        "1" => Some(AgentArg::Codex),
        "2" => Some(AgentArg::Gemini),
        "3" => Some(AgentArg::Opencode),
        "" => None,
        _ => return Err(VynxError::message("Выберите номер от 1 до 3")),
    })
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
            "Нужен терминал. Список команд: vynx --help",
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
    println!("\n  Настройка проекта  ·  {}", display_path(&project));
    println!("  Enter сохраняет текущее значение. Минус сбрасывает модель.");
    for id in ProviderId::ALL {
        let provider = cfg.providers.entry(id).or_default();
        let model = ask(&format!(
            "{} · модель [{}]",
            id.title(),
            provider.model.as_deref().unwrap_or("по умолчанию")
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
        println!("  Требует доверия · {permission}");
    }
    println!("  Файл  {}", display_path(&file));
    if ask("Сохранить? [y/N]")?.eq_ignore_ascii_case("y") {
        if std::fs::read(&file).ok() != original {
            return Err(VynxError::message(
                "Конфигурация изменилась. Откройте настройку заново",
            ));
        }
        save_project_config(&project, &cfg)?;
        println!("  Сохранено. Проверьте разрешения командой vynx trust.");
    }
    Ok(0)
}

async fn action(key: &str, project: PathBuf) -> Result<i32, VynxError> {
    match key {
        "1" | "8" => {
            let Some(agent) = choose()? else { return Ok(0) };
            let (task, access) = if key == "8" {
                println!("  Проверка отправит один запрос выбранному агенту в этом проекте.");
                if !ask("Использовать квоту? [y/N]")?.eq_ignore_ascii_case("y") {
                    return Ok(0);
                }
                (
                    "Reply with OK only. Do not use tools or read files.".to_string(),
                    AccessArg::ReadOnly,
                )
            } else {
                let task = ask("Задача")?;
                if task.is_empty() {
                    return Ok(0);
                }
                let access = match ask("1 Чтение [Enter]    2 Правки проекта")?.as_str()
                {
                    "1" | "" => AccessArg::ReadOnly,
                    "2" => AccessArg::WorkspaceWrite,
                    _ => return Err(VynxError::message("Выберите 1 или 2")),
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
            let task = ask("Задача команды (Enter для отмены)")?;
            if task.is_empty() || !ask("Запустить цепочку? [y/N]")?.eq_ignore_ascii_case("y")
            {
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
                limit: 10,
                json: false,
            })?;
            let id = ask("ID запуска (Enter для возврата)")?;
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
        _ => Err(VynxError::message("Выберите номер пункта меню")),
    }
}

pub(crate) fn usage(path: &Path) -> Result<i32, VynxError> {
    let project = canonical_project(path)?;
    let records = RunStore::from_env().list()?;
    println!("  Агент       Шаги    Со статистикой    Вход     Выход");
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
    println!("  Суммы по доступным данным истории. Остаток подписки неизвестен.");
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
        println!("  1  Один агент          2  Команда");
        println!("  3  Диагностика         4  Модели и роли");
        println!("  5  История             6  Доверие к проекту");
        println!("  7  Токены              8  Проверить доступ");
        println!("  9  Сменить проект      0  Выход\n");
        let choice = ask("Выбор")?;
        if choice.is_empty() || choice == "0" {
            return Ok(0);
        }
        if choice == "9" {
            let path = ask("Путь к проекту")?;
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
