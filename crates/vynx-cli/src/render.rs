use std::path::Path;

use vynx_agents::{AgentEvent, RunEvent, strip_ansi};
use vynx_core::{FileChange, RunRecord, RunStatus, format_duration};

/// Путь для показа пользователю: без Windows-префикса `\\?\`.
pub fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    text.into_owned()
}

/// Время запуска в локальном часовом поясе.
pub fn format_timestamp(value: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(value) {
        Ok(parsed) => parsed
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        Err(_) => value.to_string(),
    }
}

/// Однострочный фрагмент текста задачи/ошибки.
pub fn short_text(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = single.chars().count();
    if count <= max_chars {
        return single;
    }
    let head: String = single.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

pub fn status_badge(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Succeeded => "[ok]",
        RunStatus::Failed => "[!!]",
        RunStatus::Cancelled => "[--]",
        RunStatus::Pending | RunStatus::Running => "[..]",
    }
}

/// Короткая метка режима запуска: тип, параллельность/worktree.
pub fn run_mode_label(record: &RunRecord) -> String {
    let mut parts = vec![record.kind.label_ru().to_string()];
    if record.parallel {
        parts.push("параллельно".into());
    } else if record.isolated {
        parts.push("worktree".into());
    }
    parts.join(" · ")
}

/// Строки про изменённые файлы (для вывода в терминал).
pub fn changes_lines(changes: &Option<Vec<FileChange>>) -> Vec<String> {
    match changes {
        None => vec![
            "Файлы: изменения не отслеживались (папка не git-репозиторий или git недоступен)."
                .to_string(),
        ],
        Some(list) if list.is_empty() => {
            vec!["Рабочая копия git: изменений после запуска нет.".to_string()]
        }
        Some(list) => {
            let mut lines = vec!["Файлы в рабочей копии после запуска:".to_string()];
            for change in list {
                let note = if change.preexisting {
                    "  (уже был изменён до запуска)"
                } else {
                    ""
                };
                lines.push(format!("  {:<2} {}{}", change.status, change.path, note));
            }
            lines
        }
    }
}

/// Событие хода работы агента → строка в stderr.
pub fn print_run_event(event: &RunEvent) {
    match event {
        RunEvent::Agent {
            provider,
            event: AgentEvent::Progress { message },
        } => eprintln!("[{provider}] {}", short_text(message, 400)),
        RunEvent::Agent {
            provider,
            event: AgentEvent::Error { message },
        } => eprintln!("[{provider}] ошибка: {}", short_text(message, 400)),
        RunEvent::Stderr { provider, line } => {
            let cleaned = strip_ansi(line);
            let trimmed = cleaned.trim();
            if !trimmed.is_empty() {
                eprintln!("[{provider}] {}", short_text(trimmed, 400));
            }
        }
    }
}

/// Итоговый ответ одиночного запуска — в stdout (без лишних украшений).
pub fn print_single_final(record: &RunRecord) {
    if let Some(text) = record.last_final_response() {
        println!("{text}");
    }
}

/// Отчёт команды: ответы каждого шага в виде Markdown-разделов (stdout).
pub fn print_team_report(record: &RunRecord) {
    let mut printed = false;
    for step in &record.steps {
        let Some(response) = step
            .final_response
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        if printed {
            println!();
        }
        println!("## {}. {} · {}", step.index, step.role, step.agent.title());
        println!();
        println!("{response}");
        printed = true;
    }
}

/// Строка про токены для терминала (только если CLI их сообщил).
pub fn usage_suffix(usage: Option<&vynx_core::Usage>) -> String {
    usage
        .and_then(|usage| usage.summary_ru())
        .map(|summary| format!(" · токены: {summary}"))
        .unwrap_or_default()
}

/// Короткий итог запуска в stderr: статус, шаги команды, изменённые файлы, логи.
pub fn print_summary(record: &RunRecord, run_dir: &Path, team: bool) {
    let duration = record
        .duration_ms
        .map(format_duration)
        .unwrap_or_else(|| "—".to_string());

    match record.status {
        RunStatus::Succeeded => {
            if team {
                eprintln!("Итог команды: успешно за {duration}.");
            } else if let Some(step) = record.steps.first() {
                let model = step
                    .model
                    .as_deref()
                    .map(|model| format!(" · модель {model}"))
                    .unwrap_or_default();
                eprintln!(
                    "Готово за {duration} · {} · доступ: {}{}{}.",
                    step.agent,
                    step.access,
                    model,
                    usage_suffix(step.usage.as_ref())
                );
            } else {
                eprintln!("Готово за {duration}.");
            }
        }
        RunStatus::Cancelled => {
            eprintln!("Запуск остановлен пользователем за {duration}.");
        }
        RunStatus::Failed => {
            if team {
                eprintln!("Итог команды: ошибка за {duration}.");
            } else {
                eprintln!("Запуск завершился с ошибкой за {duration}.");
            }
            if let Some(error) = &record.error {
                eprintln!("Причина: {}", short_text(error, 600));
            }
            if let Some(hint) = record
                .steps
                .iter()
                .rev()
                .find_map(|step| step.hint.as_deref())
            {
                eprintln!("Подсказка: {hint}");
            }
        }
        RunStatus::Pending | RunStatus::Running => {
            eprintln!("Запуск ещё выполняется.");
        }
    }

    if team {
        for step in &record.steps {
            let details = match (step.status, step.duration_ms) {
                (RunStatus::Succeeded, Some(ms)) => format!(
                    " · {}{}",
                    format_duration(ms),
                    usage_suffix(step.usage.as_ref())
                ),
                (RunStatus::Pending, _) => " · не запускался".to_string(),
                (RunStatus::Cancelled, _) => " · остановлен".to_string(),
                (RunStatus::Failed, _) => match &step.error {
                    Some(error) => format!(" · {}", short_text(error, 200)),
                    None => String::new(),
                },
                _ => String::new(),
            };
            let branch = step
                .worktree_branch
                .as_deref()
                .map(|branch| format!(" · ветка {branch}"))
                .unwrap_or_default();
            eprintln!(
                "  {} {}. {} · {} · {} · {}{}{}",
                status_badge(step.status),
                step.index,
                step.role,
                step.agent,
                step.access,
                step.status.label_ru(),
                details,
                branch
            );
        }
    }

    if let Some(merge) = &record.merge {
        for line in vynx_core::worktree::merge_report_lines(merge) {
            eprintln!("{line}");
        }
    }

    for line in changes_lines(&record.changes) {
        eprintln!("{line}");
    }
    eprintln!("Логи и запись запуска: {}", display_path(run_dir));
}
