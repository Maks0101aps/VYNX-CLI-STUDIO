use std::path::Path;

use vynx_agents::{AgentEvent, RunEvent, strip_ansi};
use vynx_core::{FileChange, RunRecord, RunStatus, format_duration};

/// User-facing path without the Windows `\\?\` verbatim prefix.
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

/// Run timestamp formatted in the local timezone.
pub fn format_timestamp(value: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(value) {
        Ok(parsed) => parsed
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        Err(_) => value.to_string(),
    }
}

/// Single-line snippet of a task or error message.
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

/// Short run mode label: kind, parallelism/worktree.
pub fn run_mode_label(record: &RunRecord) -> String {
    let mut parts = vec![record.kind.label_ru().to_string()];
    if record.parallel {
        parts.push("parallel".into());
    } else if record.isolated {
        parts.push("worktree".into());
    }
    parts.join(" · ")
}

/// Terminal lines describing changed files.
pub fn changes_lines(changes: &Option<Vec<FileChange>>) -> Vec<String> {
    match changes {
        None => vec![
            "Files: changes were not tracked (folder is not a git repository or git is unavailable)."
                .to_string(),
        ],
        Some(list) if list.is_empty() => {
            vec!["Git working tree: no changes after the run.".to_string()]
        }
        Some(list) => {
            let mut lines = vec!["Files in working tree after the run:".to_string()];
            for change in list {
                let note = if change.preexisting {
                    "  (already modified before run)"
                } else {
                    ""
                };
                lines.push(format!("  {:<2} {}{}", change.status, change.path, note));
            }
            lines
        }
    }
}

/// Agent progress event → stderr line.
pub fn print_run_event(event: &RunEvent) {
    match event {
        RunEvent::Agent {
            provider,
            event: AgentEvent::Progress { message },
        } => eprintln!("[{provider}] {}", short_text(message, 400)),
        RunEvent::Agent {
            provider,
            event: AgentEvent::Error { message },
        } => eprintln!("[{provider}] error: {}", short_text(message, 400)),
        RunEvent::Stderr { provider, line } => {
            let cleaned = strip_ansi(line);
            let trimmed = cleaned.trim();
            if !trimmed.is_empty() {
                eprintln!("[{provider}] {}", short_text(trimmed, 400));
            }
        }
    }
}

/// Final response of a single run — printed to stdout (without extra decoration).
pub fn print_single_final(record: &RunRecord) {
    if let Some(text) = record.last_final_response() {
        println!("{text}");
    }
}

/// Team report: each step's response as a Markdown section (stdout).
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

/// Token usage suffix for terminal output (only if reported by the CLI).
pub fn usage_suffix(usage: Option<&vynx_core::Usage>) -> String {
    usage
        .and_then(|usage| usage.summary_ru())
        .map(|summary| format!(" · tokens: {summary}"))
        .unwrap_or_default()
}

/// Short run summary to stderr: status, team steps, changed files, logs.
pub fn print_summary(record: &RunRecord, run_dir: &Path, team: bool) {
    let duration = record
        .duration_ms
        .map(format_duration)
        .unwrap_or_else(|| "—".to_string());

    match record.status {
        RunStatus::Succeeded => {
            if team {
                eprintln!("Team result: succeeded in {duration}.");
            } else if let Some(step) = record.steps.first() {
                let model = step
                    .model
                    .as_deref()
                    .map(|model| format!(" · model {model}"))
                    .unwrap_or_default();
                eprintln!(
                    "Done in {duration} · {} · access: {}{}{}.",
                    step.agent,
                    step.access,
                    model,
                    usage_suffix(step.usage.as_ref())
                );
            } else {
                eprintln!("Done in {duration}.");
            }
        }
        RunStatus::Cancelled => {
            eprintln!("Run cancelled by user after {duration}.");
        }
        RunStatus::Failed => {
            if team {
                eprintln!("Team result: failed after {duration}.");
            } else {
                eprintln!("Run failed after {duration}.");
            }
            if let Some(error) = &record.error {
                eprintln!("Reason: {}", short_text(error, 600));
            }
            if let Some(hint) = record
                .steps
                .iter()
                .rev()
                .find_map(|step| step.hint.as_deref())
            {
                eprintln!("Hint: {hint}");
            }
        }
        RunStatus::Pending | RunStatus::Running => {
            eprintln!("Run is still in progress.");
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
                (RunStatus::Pending, _) => " · not started".to_string(),
                (RunStatus::Cancelled, _) => " · cancelled".to_string(),
                (RunStatus::Failed, _) => match &step.error {
                    Some(error) => format!(" · {}", short_text(error, 200)),
                    None => String::new(),
                },
                _ => String::new(),
            };
            let branch = step
                .worktree_branch
                .as_deref()
                .map(|branch| format!(" · branch {branch}"))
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
    eprintln!("Logs and run record: {}", display_path(run_dir));
}
