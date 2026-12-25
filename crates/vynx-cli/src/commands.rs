pub(crate) mod menu;
use std::collections::BTreeMap;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use crate::cli::*;
use crate::render::*;
use tokio::sync::{mpsc, watch};
use vynx_agents::{ProviderStatus, RunEvent, probe};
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
    }
}

// ---------------------------------------------------------------------------
// Общие помощники
// ---------------------------------------------------------------------------

pub(crate) fn canonical_project(path: &Path) -> Result<PathBuf, VynxError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let canonical = dunce::canonicalize(&absolute).map_err(|_| VynxError::ProjectNotFound {
        path: path.to_path_buf(),
    })?;
    if !canonical.is_dir() {
        return Err(VynxError::ProjectNotDir {
            path: path.to_path_buf(),
        });
    }
    Ok(canonical)
}

pub(crate) fn project_name(project: &Path, config: &ProjectConfig) -> String {
    if let Some(name) = config
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return name.to_string();
    }
    project
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("project")
        .to_string()
}

pub(crate) fn provider_cfg(
    configs: &BTreeMap<ProviderId, ProviderConfig>,
    provider: ProviderId,
) -> ProviderConfig {
    configs.get(&provider).cloned().unwrap_or_default()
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
    let codex_cfg = provider_cfg(configs, ProviderId::Codex);
    let gemini_cfg = provider_cfg(configs, ProviderId::Gemini);
    let opencode_cfg = provider_cfg(configs, ProviderId::Opencode);
    let (codex, gemini, opencode) = tokio::join!(
        probe(ProviderId::Codex, &codex_cfg),
        probe(ProviderId::Gemini, &gemini_cfg),
        probe(ProviderId::Opencode, &opencode_cfg),
    );
    vec![codex, gemini, opencode]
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

/// Достать текст задачи из аргумента, --prompt, --task-file или stdin.
fn resolve_task(input: &TaskInput) -> Result<String, VynxError> {
    let raw = if let Some(task) = &input.task {
        task.clone()
    } else if let Some(prompt) = &input.prompt {
        prompt.clone()
    } else if let Some(file) = &input.task_file {
        std::fs::read_to_string(file).map_err(|err| {
            VynxError::message(format!(
                "не удалось прочитать файл задачи {}: {err}",
                display_path(file)
            ))
        })?
    } else if !std::io::stdin().is_terminal() {
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        buffer
    } else {
        return Err(VynxError::message(
            "не указана задача: передайте текст аргументом, через --prompt, --task-file или stdin (например: vynx run --agent codex \"исправь баг\")",
        ));
    };

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VynxError::message(
            "текст задачи пуст: передайте непустой текст задачи",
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
            "Внимание: {step_label} работает в режиме full-access — агент может менять файлы и выполнять команды без подтверждений."
        );
    }
}

/// Убрать осиротевшие worktree завершённых/пропавших запусков (не мешая итогу).
pub(crate) fn prune_worktrees_quietly(store: &RunStore) {
    let _ = worktree::prune_orphans(store, &worktree::worktrees_root(), None);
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

    println!("VYNX doctor — проверка агентов");
    println!("Проверяется версия CLI. Для проверки доступа выберите пункт 8 в меню vynx.");
    if let Some(project) = &project {
        println!("Проект: {}", display_path(project));
    }
    println!();

    for status in &statuses {
        if status.available {
            println!(
                "[ok]   {} ({}) — {}",
                status.provider.title(),
                status.provider,
                status.version.as_deref().unwrap_or("версия неизвестна")
            );
            if let Some(binary) = &status.binary {
                println!("       {binary}");
            }
            if let Some(warning) = &status.warning {
                println!("       предупреждение: {warning}");
            }
        } else if let Some(binary) = &status.binary {
            println!(
                "[!!]   {} ({}) — найден, но не запускается: {binary}",
                status.provider.title(),
                status.provider
            );
            if let Some(error) = &status.error {
                println!("       {error}");
            }
        } else {
            println!(
                "[--]   {} ({}) — не найден",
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
        println!("Можно работать: как минимум один агент готов.");
    } else {
        println!("Ни один агент не готов: установите хотя бы один официальный CLI.");
    }
    println!();
    println!("Вход выполняется в официальных CLI — VYNX не хранит логины и токены:");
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
                    "[ok] {:<8} готов — {} ({})",
                    status.provider.as_str(),
                    status.version.as_deref().unwrap_or("версия неизвестна"),
                    status.binary.as_deref().unwrap_or(&status.requested)
                );
                if let Some(warning) = &status.warning {
                    println!("     предупреждение: {warning}");
                }
            } else {
                println!(
                    "[--] {:<8} недоступен — {}",
                    status.provider.as_str(),
                    status.error.as_deref().unwrap_or("не найден")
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
            "настройки уже существуют: {}\nИспользуйте `vynx init --force`, чтобы перезаписать их.",
            display_path(&path)
        )));
    }

    let config = ProjectConfig::template();
    save_project_config(&project, &config)?;
    let name = project_name(&project, &config);

    println!(
        "Созданы настройки проекта «{name}»: {}",
        display_path(&path)
    );
    println!(
        "Команда по умолчанию: planner (Gemini, read-only) → builder (Codex, workspace-write) → reviewer (OpenCode, read-only)."
    );
    if let Some(hint) = trust::init_trust_hint(&project) {
        println!("{hint}");
    }
    println!(
        "Проверьте агентов: vynx doctor --project \"{}\"",
        display_path(&project)
    );
    Ok(0)
}

// ---------------------------------------------------------------------------
// run — один агент
// ---------------------------------------------------------------------------

async fn cmd_run(args: RunArgs) -> Result<i32, VynxError> {
    let project = canonical_project(&args.project)?;
    let (project_cfg, configs) = load_configs(&project)?;
    let task = resolve_task(&args.input)?;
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
            "" => return Err(VynxError::message("--model не может быть пустым")),
            trimmed => Some(trimmed.to_string()),
        },
        None => None,
    };
    let model = model_override.clone().or_else(|| config.model.clone());

    // Проверяем доступность до создания записи в истории.
    let status = probe(provider, &config).await;
    if !status.available {
        let mut message = format!("агент {} сейчас недоступен", provider.title());
        if let Some(error) = &status.error {
            message.push_str(&format!(": {error}"));
        }
        message.push_str(&format!(
            "\nПроверьте установку: vynx doctor --project \"{}\"",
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
    // Изолированный запуск невозможен в не-git папке или с грязной рабочей копией:
    // проверяем до создания записи в истории.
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
            .map(|branch| format!(", ветка {branch}"))
            .unwrap_or_default();
        eprintln!(
            "Проект: «{}» ({}){}",
            record.project.name,
            display_path(&project),
            branch
        );
        eprintln!(
            "Агент: {} · доступ: {} ({}) · модель: {} · лимит: {timeout_secs} с",
            provider.title(),
            access.as_str(),
            access.label_ru(),
            model.as_deref().unwrap_or("выбор CLI по умолчанию")
        );
        if let Some(base) = &base_commit {
            eprintln!(
                "Режим: изолированный worktree (база {}) · сведение: {}",
                worktree::short_commit(base),
                merge_strategy.as_str()
            );
        }
        eprintln!("Запуск: {run_id}");
    }
    if !args.json {
        print_access_warning(access, "запуск агента");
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
// team run — цепочка ролей
// ---------------------------------------------------------------------------

pub(crate) fn safe_slug(text: &str) -> String {
    let slug: String = text
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "step".to_string()
    } else {
        trimmed.to_string()
    }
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

    // --- режим --plan: показать план и доступность, ничего не запускать ---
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
            "План команды · проект «{name}» ({})",
            display_path(&project)
        );
        if args.parallel {
            println!(
                "Режим: параллельно, до {} шагов одновременно, каждый в своём worktree · сведение: {}",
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
                    "готов ({})",
                    status.version.as_deref().unwrap_or("версия неизвестна")
                )
            } else {
                format!(
                    "недоступен: {}",
                    status.error.as_deref().unwrap_or("не найден")
                )
            };
            println!(
                "  {}. {} · {} · {} · модель: {} · {}",
                index + 1,
                step.effective_name(),
                step.agent.title(),
                step.effective_access(),
                cfg.model.as_deref().unwrap_or("выбор CLI"),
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
                "Все агенты доступны. Запуск: vynx team run --project \"{}\" \"текст задачи\"",
                display_path(&project)
            );
        } else {
            println!(
                "Недоступны: {}. Установите CLI или измените команду в .vynx/config.json.",
                unavailable.join(", ")
            );
        }
        return Ok(0);
    }

    let task = resolve_task(&args.input)?;

    // Предварительная проверка: не запускаем цепочку, если кого-то из агентов нет.
    let unavailable: Vec<&ProviderStatus> = needed
        .iter()
        .filter_map(|provider| statuses.get(provider))
        .filter(|status| !status.available)
        .collect();
    if !unavailable.is_empty() {
        let mut lines = vec!["команда не запущена: часть агентов недоступна".to_string()];
        for status in unavailable {
            lines.push(format!(
                "  {}: {}",
                status.provider.title(),
                status.error.as_deref().unwrap_or("не найден")
            ));
        }
        lines.push(format!(
            "Проверьте: vynx doctor --project \"{}\"",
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
    // Параллельный запуск требует чистый git-репозиторий: проверяем до записи в историю.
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
            .map(|branch| format!(", ветка {branch}"))
            .unwrap_or_default();
        eprintln!(
            "Команда · проект «{}» ({}){} · шагов: {}",
            record.project.name,
            display_path(&project),
            branch,
            total
        );
        if let Some(base) = &base_commit {
            eprintln!(
                "Режим: параллельно (до {jobs} шагов одновременно), worktree от {} · сведение: {}",
                worktree::short_commit(base),
                merge_strategy.as_str()
            );
        }
        eprintln!("Задача: {}", short_text(&task, 140));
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
                        "Шаг {}/{} · {} · {} · {}",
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
                        &format!("шаг {}/{} ({})", step.index, total, step.role),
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
// history
// ---------------------------------------------------------------------------

fn cmd_history(args: HistoryArgs) -> Result<i32, VynxError> {
    match args.command {
        Some(HistoryCommand::Show(show)) => cmd_history_show(show),
        None => cmd_history_list(args.list),
    }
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
    let total = records.len();
    records.truncate(args.limit);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&records)?);
        return Ok(0);
    }

    if records.is_empty() {
        if total_all == 0 {
            println!("История запусков пуста.");
        } else {
            println!("Запусков по фильтру не найдено.");
        }
        return Ok(0);
    }

    println!(
        "История запусков (показано {}, всего {total}):",
        records.len()
    );
    for record in &records {
        println!(
            "{}  {}  {:<10}  {:<18}  {} — {}",
            record.id,
            format_timestamp(&record.started_at),
            record.status.label_ru(),
            run_mode_label(record),
            record.project.name,
            short_text(&record.task, 60)
        );
    }
    println!();
    println!("Подробнее: vynx history show <ID>");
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
        .map(|branch| format!(", ветка {branch}"))
        .unwrap_or_default();
    let duration = record
        .duration_ms
        .map(format_duration)
        .unwrap_or_else(|| "—".to_string());

    println!("Запуск {}", record.id);
    println!(
        "Проект: «{}» ({}){}",
        record.project.name, record.project.path, branch
    );
    println!(
        "Тип: {} · статус: {} · длительность: {} · начат: {}",
        run_mode_label(&record),
        record.status.label_ru(),
        duration,
        format_timestamp(&record.started_at)
    );
    if let Some(base) = &record.base_commit {
        println!(
            "Worktree: {} · база {}",
            if record.parallel {
                "параллельные шаги в отдельных worktree"
            } else {
                "изолированная копия"
            },
            worktree::short_commit(base)
        );
    }
    if let Some(error) = &record.error {
        println!("Причина: {}", short_text(error, 600));
    }
    println!();
    println!("Задача:");
    for line in record.task.lines() {
        println!("  {line}");
    }

    println!();
    println!("Шаги:");
    for step in &record.steps {
        let model = step
            .model
            .as_deref()
            .map(|model| format!(" · модель {model}"))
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
            step.status.label_ru(),
            model,
            duration,
            usage_suffix(step.usage.as_ref())
        );
        if let Some(error) = &step.error {
            println!("     ошибка: {}", short_text(error, 400));
        }
        if let Some(hint) = &step.hint {
            println!("     подсказка: {hint}");
        }
        if let Some(branch) = &step.worktree_branch {
            let commit = step
                .commit
                .as_deref()
                .map(|commit| format!(" · коммит {}", worktree::short_commit(commit)))
                .unwrap_or_else(|| " · без изменений".to_string());
            println!("     ветка: {branch}{commit}");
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
            println!("     изменения шага: {}", files.join(", "));
        }
        if let Some(conflict) = record
            .merge
            .as_ref()
            .and_then(|report| report.steps.iter().find(|s| s.step_index == step.index))
            && !conflict.conflicts.is_empty()
        {
            println!("     конфликты: {}", conflict.conflicts.join(", "));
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
                println!("Diff шагов:");
                printed_diff = true;
            }
            println!();
            println!(
                "### Шаг {} · {} · {}",
                step.index,
                step.role,
                step.agent.title()
            );
            println!();
            println!("{diff}");
        }
        if !printed_diff {
            println!();
            println!("Сохранённых diff шагов нет.");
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
            println!("Ответы:");
            printed_responses = true;
        }
        println!();
        println!(
            "### Шаг {} · {} · {}",
            step.index,
            step.role,
            step.agent.title()
        );
        println!();
        println!("{response}");
    }
    if !printed_responses {
        println!("Ответов нет.");
    }

    println!();
    println!("Логи и запись запуска: {}", display_path(&run_dir));
    Ok(0)
}

// ---------------------------------------------------------------------------
// worktrees — очистка осиротевших копий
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
                println!("Корень worktree: {}", display_path(&root));
                if report.removed.is_empty() && report.errors.is_empty() {
                    println!("Осиротевших worktree нет.");
                } else {
                    for path in &report.removed {
                        println!("Удалён worktree: {}", display_path(path));
                    }
                    for branch in &report.removed_branches {
                        println!("Удалена ветка: {branch}");
                    }
                    for error in &report.errors {
                        println!("Ошибка: {error}");
                    }
                }
            }
            Ok(if report.errors.is_empty() { 0 } else { 1 })
        }
    }
}

// ---------------------------------------------------------------------------
// trust — доверие к локальной конфигурации проекта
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
            println!("Список доверенных проектов пуст.");
        } else {
            println!("Доверенные проекты ({}):", store.projects.len());
            for (path, record) in &store.projects {
                println!("  {path}");
                println!("    подтверждено: {}", record.trusted_at);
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
            println!("Доверие к проекту отозвано: {path_text}");
        } else {
            println!("Проект не был в списке доверенных: {path_text}");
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
            println!("Доверие подтверждено: {path_text}");
            if record.permissions.is_empty() {
                println!("Опасных разрешений в локальном конфиге нет — доверие не требуется.");
            } else {
                println!("Подтверждённые разрешения:");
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

    println!("Проект: {path_text}");
    println!("Конфигурация: {config_path}");
    let state_label = match &state {
        trust::TrustState::NotRequired => "доверие не требуется (опасных разрешений нет)",
        trust::TrustState::Trusted { .. } => "доверен",
        trust::TrustState::Untrusted => "не доверен",
        trust::TrustState::Changed { .. } => "разрешения изменились после подтверждения",
    };
    println!("Статус доверия: {state_label}");
    if let Some(record) = state.record() {
        println!("Подтверждено: {}", record.trusted_at);
    }
    if permissions.is_empty() {
        println!("Разрешения из локального конфига: опасных нет.");
    } else {
        println!("Разрешения из локального конфига:");
        for line in &permissions {
            println!("  - {line}");
        }
    }
    match &state {
        trust::TrustState::NotRequired | trust::TrustState::Trusted { .. } => {}
        trust::TrustState::Untrusted => {
            println!("Проект не доверен. Проверьте разрешения и подтвердите:");
            println!("  vynx trust --project \"{path_text}\" --grant");
        }
        trust::TrustState::Changed { added, removed, .. } => {
            if !added.is_empty() {
                println!("Добавлены:");
                for line in added {
                    println!("  + {line}");
                }
            }
            if !removed.is_empty() {
                println!("Удалены:");
                for line in removed {
                    println!("  - {line}");
                }
            }
            println!("Подтвердите новые разрешения:");
            println!("  vynx trust --project \"{path_text}\" --grant");
        }
    }
    Ok(0)
}
