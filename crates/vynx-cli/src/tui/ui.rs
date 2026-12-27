//! Ratatui rendering for the VYNX TUI.
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Row, Table, Wrap,
};

use super::app::{
    App, ChatMessage, ChatMsgKind, Focus, Modal, ProbeView, RunPurpose, SettingRow, aggregate_usage,
};
use super::input::{TextInput, wrap_text};
use super::theme as th;
use crate::render::{
    changes_lines, display_path, format_timestamp, run_mode_label, short_text, status_badge,
};
use vynx_core::config::TeamStepConfig;
use vynx_core::{AccessMode, ProviderId, RunKind, RunStatus, format_duration, trust};

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    frame.render_widget(Block::default().style(th::base_style()), area);
    if area.width < 64 || area.height < 16 {
        let p = Paragraph::new(
            "Terminal window is too small.\nResize to at least 64×16.\n\nEsc — return to menu",
        )
        .style(th::base_style().fg(th::AMBER))
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true });
        let chunk = centered_rect(80, 40, area);
        frame.render_widget(p, chunk);
        return;
    }

    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(area);

    draw_header(frame, app, vertical[0]);
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(28), Constraint::Min(20)])
        .split(vertical[1]);
    draw_sidebar(frame, app, body[0]);
    draw_content(frame, app, body[1]);
    draw_toast_bar(frame, app, vertical[2]);
    draw_hotkey_bar(frame, app, vertical[3]);

    if let Some(modal) = &app.modal {
        draw_modal(frame, app, modal, area);
    }
}

pub fn draw_closing(frame: &mut Frame, _app: &App) {
    let area = frame.area();
    frame.render_widget(Block::default().style(th::base_style()), area);
    frame.render_widget(
        Paragraph::new(format!(
            "{}  Stopping agents and saving history…",
            th::spinner_frame(0)
        ))
        .style(th::base_style().fg(th::CYAN).add_modifier(Modifier::BOLD))
        .alignment(Alignment::Center),
        centered_rect(70, 20, area),
    );
}

fn rounded_block(title: String, focused: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused {
            th::BORDER_ACCENT
        } else {
            th::BORDER
        }))
        .style(th::panel_style())
        .title(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(if focused { th::VIOLET } else { th::MUTED })
                .add_modifier(Modifier::BOLD),
        ))
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    let logo = Line::from(vec![
        Span::styled(
            " V Y N X ",
            Style::default().fg(th::VIOLET).add_modifier(Modifier::BOLD),
        ),
        Span::styled("▸ ", Style::default().fg(th::CYAN)),
        Span::styled(
            format!("Terminal {}", env!("CARGO_PKG_VERSION")),
            Style::default().fg(th::CYAN).add_modifier(Modifier::BOLD),
        ),
        Span::styled("   ", Style::default()),
        Span::styled(app.project_display(), th::muted_style().fg(th::TEXT)),
    ]);
    let sub = Line::from(vec![
        Span::styled(" Project · ", th::muted_style()),
        Span::styled(
            trust_label(&app.trust_state).0.to_string(),
            Style::default().fg(trust_label(&app.trust_state).1),
        ),
        Span::styled(" · 1–9/Alt+1–9 tabs · ? help", th::muted_style()),
    ]);
    let left = Paragraph::new(vec![logo, sub]).style(th::panel_style());
    frame.render_widget(left, cols[0]);

    let mut spans = vec![Span::raw(" ")];
    for (idx, p) in ProviderId::ALL.into_iter().enumerate() {
        let probe = app.probes.get(&p).cloned().unwrap_or(ProbeView::Checking);
        let busy = app
            .active_run
            .as_ref()
            .and_then(|run| run.steps.iter().find(|s| s.status == RunStatus::Running))
            .is_some_and(|s| s.agent == p);
        let (icon, color) = if busy {
            (th::spinner_frame(app.tick), th::CYAN)
        } else {
            match &probe {
                ProbeView::Checking => (th::spinner_frame(app.tick), th::AMBER),
                ProbeView::Done(s) if s.available => ("●", th::GREEN),
                ProbeView::Done(_) => ("●", th::RED),
            }
        };
        spans.push(Span::styled(format!("{icon} "), Style::default().fg(color)));
        spans.push(Span::styled(
            p.title(),
            Style::default()
                .fg(th::provider_color(p))
                .add_modifier(Modifier::BOLD),
        ));
        if idx < 2 {
            spans.push(Span::styled("  ", Style::default()));
        }
    }
    let right = Paragraph::new(vec![
        Line::from(spans),
        Line::from(vec![Span::styled(
            format!(
                "  F5 refresh status   {}",
                if app.active_run.is_some() {
                    "· running"
                } else {
                    "· ready"
                }
            ),
            th::muted_style(),
        )]),
    ])
    .alignment(Alignment::Right)
    .style(th::panel_style());
    frame.render_widget(right, cols[1]);
}

fn trust_label(state: &trust::TrustState) -> (&'static str, Color) {
    match state {
        trust::TrustState::NotRequired => ("safe config", th::GREEN),
        trust::TrustState::Trusted { .. } => ("trusted", th::GREEN),
        trust::TrustState::Untrusted => ("untrusted", th::AMBER),
        trust::TrustState::Changed { .. } => ("permissions changed", th::AMBER),
    }
}

fn draw_sidebar(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Sidebar;
    let block = rounded_block("MENU".into(), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line> = Vec::new();
    for (i, label) in super::app::MENU_LABELS.iter().enumerate() {
        let is_sel = app.selected == i;
        let is_cursor = is_sel && focused;
        let bg = if is_cursor {
            th::selected_style()
        } else if is_sel {
            Style::default()
                .bg(th::PANEL_ALT)
                .fg(th::VIOLET)
                .add_modifier(Modifier::BOLD)
        } else {
            th::panel_style()
        };
        let marker = if is_sel { "▸" } else { " " };
        let mut text = format!(" {marker} {} {label}", i + 1);
        let pad = 26usize.saturating_sub(text.chars().count());
        text.push_str(&" ".repeat(pad));
        let style = if is_cursor || is_sel {
            bg
        } else {
            Style::default().bg(th::PANEL).fg(th::TEXT)
        };
        lines.push(Line::styled(text, style));
    }
    frame.render_widget(Paragraph::new(lines), inner);

    // Live agent status summary at the bottom of the sidebar.
    let bottom = Rect {
        x: inner.x,
        y: inner.y + inner.height.saturating_sub(8),
        width: inner.width,
        height: inner.height.min(8),
    };
    frame.render_widget(
        Block::default()
            .style(th::panel_style())
            .borders(ratatui::widgets::Borders::TOP)
            .border_style(Style::default().fg(th::BORDER)),
        bottom,
    );
    let mut agent_lines = vec![Line::styled(
        " LIVE AGENTS",
        th::muted_style().add_modifier(Modifier::BOLD),
    )];
    for p in ProviderId::ALL {
        let probe = app.probes.get(&p).cloned().unwrap_or(ProbeView::Checking);
        let (icon, color) = match &probe {
            ProbeView::Checking => (th::spinner_frame(app.tick), th::AMBER),
            ProbeView::Done(s) if s.available => ("●", th::GREEN),
            ProbeView::Done(_) => ("○", th::RED),
        };
        agent_lines.push(Line::from(vec![
            Span::styled(format!(" {icon} "), Style::default().fg(color)),
            Span::styled(p.title(), Style::default().fg(th::provider_color(p))),
            Span::styled(
                format!("  {}", probe.badge()),
                th::muted_style().fg(if probe.is_ready() {
                    th::TEXT
                } else {
                    th::MUTED
                }),
            ),
        ]));
    }
    agent_lines.push(Line::styled(
        if app.dirty_config {
            " * unsaved settings"
        } else {
            " F1 help · Esc back"
        },
        if app.dirty_config {
            Style::default().fg(th::AMBER).bg(th::PANEL)
        } else {
            th::muted_style().bg(th::PANEL)
        },
    ));
    frame.render_widget(Paragraph::new(agent_lines).style(th::panel_style()), bottom);
}

fn draw_content(frame: &mut Frame, app: &App, area: Rect) {
    match app.selected {
        0 => draw_chat(frame, app, area),
        1 => draw_team(frame, app, area),
        2 => draw_diagnostics(frame, app, area),
        3 => draw_settings(frame, app, area),
        4 => draw_history(frame, app, area),
        5 => draw_trust(frame, app, area),
        6 => draw_usage(frame, app, area),
        7 => draw_access(frame, app, area),
        8 => draw_project_switch(frame, app, area),
        _ => {}
    }
}

fn draw_chat(frame: &mut Frame, app: &App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(live_strip_height(app)),
            Constraint::Length(input_height(&app.chat.input, area.width.saturating_sub(4))),
        ])
        .split(area);

    let provider = app.chat.provider;
    let bar = rounded_block(
        format!(
            "Chat · {} · model: {} · access: {}",
            provider.title(),
            app.effective_chat_model().unwrap_or_else(|| "auto".into()),
            app.chat.access.as_str()
        ),
        app.focus == Focus::Content,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" Tab", Style::default().fg(th::CYAN)),
            Span::styled(" switch agent  ", th::muted_style()),
            Span::styled("F2", Style::default().fg(th::CYAN)),
            Span::styled(" model  ", th::muted_style()),
            Span::styled("/access", Style::default().fg(th::CYAN)),
            Span::styled(" mode  ·  ", th::muted_style()),
            Span::styled(provider_hint_text(app), th::muted_style()),
        ]))
        .style(th::panel_style()),
        bar.inner(rows[0]),
    );
    frame.render_widget(bar, rows[0]);

    let chat_focused = app.focus == Focus::Content;
    let transcript_block = rounded_block("Conversation".into(), chat_focused);
    let inner = transcript_block.inner(rows[1]);
    frame.render_widget(transcript_block, rows[1]);
    render_messages(
        frame,
        inner,
        &app.chat.messages,
        app.chat.scroll,
        app.chat.stick_bottom,
    );

    draw_live_strip(frame, app, rows[2], RunPurpose::Chat);

    let input_title = if app.active_run.is_some() {
        "Agent running · typing allowed, send after completion (Esc — stop)".into()
    } else {
        "Task · Enter — send · ↑↓ — history · Esc — menu".into()
    };
    draw_input_box(
        frame,
        rows[3],
        input_title,
        &app.chat.input,
        chat_focused && app.active_run.is_none(),
        chat_focused,
    );
}

fn provider_hint_text(app: &App) -> &'static str {
    let p = app.chat.provider;
    match app.probes.get(&p) {
        Some(ProbeView::Checking) | None => "checking CLI…",
        Some(ProbeView::Done(s)) if s.available => "CLI ready",
        Some(ProbeView::Done(_)) => "CLI unavailable — see tab 3",
    }
}

fn live_strip_height(app: &App) -> u16 {
    match &app.active_run {
        Some(run) if !run.feed.is_empty() => 5,
        Some(_) => 3,
        None => 0,
    }
}

fn draw_live_strip(frame: &mut Frame, app: &App, area: Rect, _for_purpose: RunPurpose) {
    let Some(run) = &app.active_run else {
        return;
    };
    if area.height == 0 {
        return;
    }
    let secs = run.started.elapsed().as_secs_f64();
    let title = if run.preflight {
        format!("Checking agents · {secs:.0}s")
    } else if run.parallel {
        let running = run
            .steps
            .iter()
            .filter(|s| s.status == RunStatus::Running)
            .count();
        let done = run.steps.iter().filter(|s| s.status.is_terminal()).count();
        format!(
            "Parallel · {} running · {done}/{} done · ↑↓ step · Ctrl+X stop step · Esc all · {}",
            running,
            run.steps.len(),
            th::spinner_frame(app.tick)
        )
    } else {
        format!(
            "Step {}/{} · {} · Esc — stop",
            (run.current_step + 1).min(run.steps.len()),
            run.steps.len(),
            th::spinner_frame(app.tick)
        )
    };
    let block = rounded_block(title, true);
    let inner = block.inner(area);
    let mut lines = Vec::new();
    let ratio = if run.steps.is_empty() {
        0.0
    } else {
        let done = run.steps.iter().filter(|s| s.status.is_terminal()).count() as f64;
        if run.purpose == RunPurpose::Team {
            (done + if run.preflight { 0.0 } else { 0.15 }) / run.steps.len() as f64
        } else {
            (run.started.elapsed().as_secs() % 4) as f64 / 4.0 + 0.05
        }
    };
    let gauge_width = inner.width.saturating_sub(2).max(1) as usize;
    let filled = ((ratio.clamp(0.0, 1.0) * gauge_width as f64) as usize).min(gauge_width);
    let bar: String = "█".repeat(filled) + &"░".repeat(gauge_width - filled);
    lines.push(Line::styled(bar, Style::default().fg(th::VIOLET)));
    for entry in run
        .feed
        .iter()
        .take(inner.height.saturating_sub(1) as usize)
    {
        lines.push(Line::styled(
            format!(
                " {}",
                short_text(entry, inner.width.saturating_sub(2) as usize)
            ),
            th::muted_style().bg(th::PANEL).fg(th::TEXT),
        ));
    }
    frame.render_widget(block, area);
    frame.render_widget(Paragraph::new(lines).style(th::panel_style()), inner);
}

fn input_height(input: &TextInput, inner_width: u16) -> u16 {
    let w = inner_width.max(1) as usize;
    let lines = wrap_text(&input.text, w).len().clamp(1, 4);
    (lines + 2) as u16
}

fn draw_input_box(
    frame: &mut Frame,
    area: Rect,
    title: String,
    input: &TextInput,
    show_cursor: bool,
    focused: bool,
) {
    if area.height == 0 {
        return;
    }
    let block = rounded_block(title, focused && show_cursor || focused);
    let inner = block.inner(area);
    let w = inner.width.max(1) as usize;
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(input.text.as_str())
            .style(th::panel_style().fg(th::TEXT))
            .wrap(Wrap { trim: false }),
        inner,
    );
    if show_cursor {
        let (line, col) = input.cursor_screen_pos(w);
        let x = inner.x + (col as u16).min(inner.width.saturating_sub(1));
        let y = inner.y + (line as u16).min(inner.height.saturating_sub(1));
        frame.set_cursor_position(Position { x, y });
    }
}

fn render_messages(
    frame: &mut Frame,
    inner: Rect,
    messages: &[ChatMessage],
    scroll: usize,
    stick_bottom: bool,
) {
    let width = inner.width.saturating_sub(3).max(8) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for msg in messages {
        let (color, icon) = match &msg.kind {
            ChatMsgKind::User => (th::CYAN, "▌"),
            ChatMsgKind::Agent(p) => (th::provider_color(*p), "▌"),
            ChatMsgKind::System => (th::VIOLET, "◆"),
            ChatMsgKind::Error => (th::RED, "!"),
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {icon} "), Style::default().fg(color)),
            Span::styled(
                msg.title.clone(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if msg.meta.is_empty() {
                    String::new()
                } else {
                    format!("   {}", msg.meta)
                },
                th::muted_style().bg(th::PANEL),
            ),
        ]));
        for raw in msg.body.lines() {
            for wrapped in wrap_text(raw, width) {
                lines.push(Line::styled(
                    format!("    {wrapped}"),
                    th::panel_style().fg(if msg.kind == ChatMsgKind::Error {
                        th::RED
                    } else {
                        th::TEXT
                    }),
                ));
            }
        }
        lines.push(Line::raw(""));
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(inner.height as usize);
    let effective = if stick_bottom {
        max_scroll
    } else {
        scroll.min(max_scroll)
    };
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .style(th::panel_style())
            .scroll((effective.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

fn draw_team(frame: &mut Frame, app: &App, area: Rect) {
    let team = app.project_cfg.effective_team();
    let live_height = (team.len() as u16).clamp(3, 9) + 4;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(live_height),
            Constraint::Min(4),
            Constraint::Length(input_height(&app.team_input, area.width.saturating_sub(4))),
        ])
        .split(area);

    let focused = app.focus == Focus::Content;
    let plan_block = rounded_block(
        if app.team_parallel {
            "Team · parallel in worktrees (Ctrl+P mode, Ctrl+M merge)".into()
        } else {
            "Team · role pipeline (Ctrl+P parallel)".into()
        },
        focused,
    );
    let inner = plan_block.inner(rows[0]);
    frame.render_widget(plan_block, rows[0]);

    let mut lines = Vec::new();
    for (i, step) in team.iter().enumerate() {
        let (status, dur, activity) = team_step_status(app, step, i);
        let spinner_or_badge = if status == RunStatus::Running {
            th::spinner_frame(app.tick).to_string()
        } else {
            status_badge(status).to_string()
        };
        let selected = app
            .active_run
            .as_ref()
            .filter(|r| r.parallel)
            .is_some_and(|r| r.selected_step == i);
        let marker = if selected { "▶" } else { " " };
        let mut row_text = format!(
            " {marker}{} {} · {} · {} · {}",
            spinner_or_badge,
            status.label(),
            step.effective_name(),
            step.agent.title(),
            step.effective_access()
        );
        if let Some(ms) = dur {
            row_text.push_str(&format!(" · {}", format_duration(ms)));
        } else if status == RunStatus::Running {
            row_text.push_str(&format!(" · {:.0}s", activity.elapsed().as_secs_f64()));
        }
        lines.push(Line::from(vec![
            Span::styled(
                row_text,
                Style::default().fg(if status == RunStatus::Running {
                    th::CYAN
                } else {
                    th::TEXT
                }),
            ),
            Span::styled(
                format!("   {}", short_text(&team_activity(app, i, &activity), 34)),
                th::muted_style().bg(th::PANEL),
            ),
        ]));
    }
    let ratio = if team.is_empty() {
        0.0
    } else {
        let done = (0..team.len())
            .filter(|i| team_step_status(app, &team[*i], *i).0.is_terminal())
            .count();
        done as f64 / team.len() as f64
    };
    let gauge_width = inner.width.saturating_sub(2).max(1) as usize;
    let filled = (ratio * gauge_width as f64) as usize;
    lines.push(Line::from(vec![
        Span::styled(" Progress ", th::muted_style().bg(th::PANEL)),
        Span::styled("█".repeat(filled), Style::default().fg(th::VIOLET)),
        Span::styled(
            "░".repeat(gauge_width.saturating_sub(filled)),
            th::muted_style().bg(th::PANEL),
        ),
        Span::styled(
            format!(" {:>3.0}%", ratio * 100.0),
            Style::default().fg(th::VIOLET),
        ),
    ]));
    frame.render_widget(Paragraph::new(lines).style(th::panel_style()), inner);

    // Team transcript + latest live run events.
    let feed_block = rounded_block("Progress & step responses".into(), false);
    let feed_inner = feed_block.inner(rows[1]);
    frame.render_widget(feed_block, rows[1]);
    let mut messages = app.team_transcript.clone();
    if let Some(run) = &app.active_run
        && !run.feed.is_empty()
    {
        messages.push(ChatMessage {
            title: "In progress".into(),
            kind: ChatMsgKind::System,
            body: run
                .feed
                .iter()
                .take(5)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
            meta: format!("{:.0}s", run.started.elapsed().as_secs_f64()),
        });
    }
    render_messages(
        frame,
        feed_inner,
        &messages,
        app.team_scroll,
        app.team_scroll == 0,
    );

    draw_input_box(
        frame,
        rows[2],
        if app.active_run.is_some() {
            "Run in progress · Esc — stop all".into()
        } else if app.team_parallel {
            format!(
                "Team task · Enter — parallel (up to 2 worktrees, merge {})",
                app.team_merge.as_str()
            )
        } else {
            "Team task · Enter — start pipeline".into()
        },
        &app.team_input,
        focused && app.active_run.is_none(),
        focused,
    );
}

/// Returns (status, duration, step start time).
fn team_step_status(
    app: &App,
    step_cfg: &TeamStepConfig,
    index: usize,
) -> (RunStatus, Option<u64>, std::time::Instant) {
    let now = std::time::Instant::now();
    if let Some(run) = app
        .active_run
        .as_ref()
        .filter(|r| r.purpose == RunPurpose::Team)
        && let Some(live) = run.steps.get(index)
    {
        return (
            live.status,
            live.duration_ms,
            live.started.unwrap_or(run.started),
        );
    }
    if let Some(rec) = app.last_record.as_ref().filter(|r| r.kind == RunKind::Team)
        && let Some(s) = rec.steps.get(index)
        && s.agent == step_cfg.agent
    {
        return (s.status, s.duration_ms, now);
    }
    (RunStatus::Pending, None, now)
}

fn team_activity(app: &App, index: usize, started: &std::time::Instant) -> String {
    if let Some(run) = app
        .active_run
        .as_ref()
        .filter(|r| r.purpose == RunPurpose::Team)
        && run
            .steps
            .get(index)
            .is_some_and(|s| s.status == RunStatus::Running)
    {
        return run
            .steps
            .get(index)
            .map(|s| s.last_activity.clone())
            .unwrap_or_default();
    }
    let _ = started;
    String::new()
}

fn draw_diagnostics(frame: &mut Frame, app: &App, area: Rect) {
    let block = rounded_block("Agent CLI diagnostics".into(), app.focus == Focus::Content);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = vec![
        Line::styled(
            "Checks installation and --version output. Account sign-in is handled inside each CLI."
                .to_string(),
            th::muted_style().bg(th::PANEL),
        ),
        Line::raw(""),
    ];
    for p in ProviderId::ALL {
        let color = th::provider_color(p);
        let view = app.probes.get(&p).cloned().unwrap_or(ProbeView::Checking);
        let model = super::super::commands::provider_cfg(&app.configs, p)
            .model
            .unwrap_or_else(|| "auto".into());
        match view {
            ProbeView::Checking => {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{} {} — checking…", th::spinner_frame(app.tick), p.title()),
                        Style::default().fg(th::AMBER),
                    ),
                    Span::styled(format!(" · model {model}"), th::muted_style().bg(th::PANEL)),
                ]));
            }
            ProbeView::Done(status) => {
                let (icon, st_color, label) = if status.available {
                    (
                        "✓",
                        th::GREEN,
                        format!(
                            "ready · {}",
                            status.version.as_deref().unwrap_or("version unknown")
                        ),
                    )
                } else if status.binary.is_some() {
                    ("✗", th::RED, "found, but failed to start".to_string())
                } else {
                    ("—", th::RED, "not found in PATH".to_string())
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{icon} "), Style::default().fg(st_color)),
                    Span::styled(
                        p.title(),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("  {label}"), Style::default().fg(st_color)),
                    Span::styled(
                        format!("  · model: {model}"),
                        th::muted_style().bg(th::PANEL),
                    ),
                ]));
                if let Some(bin) = &status.binary {
                    lines.push(Line::styled(
                        format!("    path: {bin}"),
                        th::muted_style().bg(th::PANEL),
                    ));
                }
                if let Some(err) = &status.error {
                    lines.push(Line::styled(
                        format!("    error: {}", short_text(err, 140)),
                        Style::default().fg(th::RED).bg(th::PANEL),
                    ));
                }
                if let Some(w) = &status.warning {
                    lines.push(Line::styled(
                        format!("    warning: {}", short_text(w, 140)),
                        Style::default().fg(th::AMBER).bg(th::PANEL),
                    ));
                }
            }
        }
        lines.push(Line::styled(
            format!("    login: {}", login_hint_for(p)),
            th::muted_style().bg(th::PANEL),
        ));
        lines.push(Line::raw(""));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .style(th::panel_style()),
        inner,
    );
}

fn login_hint_for(p: ProviderId) -> &'static str {
    match p {
        ProviderId::Codex => "run `codex login` in your terminal",
        ProviderId::Antigravity => "run `agy login` and sign in with your Google account",
        ProviderId::Opencode => "run `opencode auth login`",
        ProviderId::Claude => "run `claude login` and sign in with your Anthropic account",
        ProviderId::Workbuddy => "run `codebuddy login` in your terminal",
        ProviderId::Zcode => "configure `zcode` or set ZAI_API_KEY / BIGMODEL_API_KEY",
        ProviderId::Kimi => "run `kimi login` and sign in with your Moonshot account",
        ProviderId::Qwen => "run `qwen` to sign in or set DASHSCOPE_API_KEY / OPENAI_API_KEY",
        ProviderId::Copilot => "run `copilot login` (or `gh auth login`) with your GitHub account",
        ProviderId::Aider => "set OPENAI_API_KEY, ANTHROPIC_API_KEY, or provider key for `aider`",
        ProviderId::Cline => "run `cline auth` or set your provider API key",
        ProviderId::Goose => "run `goose configure` to set up your provider and API key",
        ProviderId::Vibe => "run `vibe` to configure or set MISTRAL_API_KEY",
        ProviderId::Roo => "configure `roo` or set your provider API key",
        ProviderId::Kilo => "run `kilocode auth` and sign in with your Kilo Code account",
    }
}

fn draw_settings(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Content;
    let block = rounded_block(
        format!(
            "Project models & roles{}",
            if app.dirty_config {
                " · * unsaved"
            } else {
                ""
            }
        ),
        focused,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = app.settings_rows();
    let team = app.project_cfg.effective_team();
    let items: Vec<ListItem> = rows
        .iter()
        .map(|row| {
            let (label, value) = match row {
                SettingRow::Model(p) => (
                    format!("Model · {}", p.title()),
                    format!(
                        "{}  (Enter — picker)",
                        app.project_cfg
                            .providers
                            .get(p)
                            .and_then(|c| c.model.clone())
                            .unwrap_or_else(|| "default".into())
                    ),
                ),
                SettingRow::StepAgent(i) => {
                    let role = team
                        .get(*i)
                        .map(TeamStepConfig::effective_name)
                        .unwrap_or_default();
                    let agent = team.get(*i).map(|s| s.agent.title()).unwrap_or("?");
                    (
                        format!("Step {} ({}) · agent", i + 1, role),
                        format!("< {} >", agent),
                    )
                }
                SettingRow::StepAccess(i) => {
                    let role = team
                        .get(*i)
                        .map(TeamStepConfig::effective_name)
                        .unwrap_or_default();
                    let access = team
                        .get(*i)
                        .map(TeamStepConfig::effective_access)
                        .unwrap_or(AccessMode::ReadOnly);
                    (
                        format!("Step {} ({}) · access", i + 1, role),
                        format!("< {} >  {}", access.as_str(), access.label()),
                    )
                }
                SettingRow::Save => (
                    "[ Save settings ]".to_string(),
                    "s — save   g — grant trust after changing access".into(),
                ),
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {:<34} ", label), Style::default().fg(th::MUTED)),
                Span::styled(value, Style::default().fg(th::TEXT)),
            ]))
        })
        .collect();
    let mut state =
        ListState::default().with_selected(Some(app.settings_index.min(rows.len() - 1)));
    frame.render_stateful_widget(
        List::new(items)
            .style(th::panel_style())
            .highlight_style(th::selected_style())
            .highlight_symbol(""),
        inner,
        &mut state,
    );
}

fn draw_history(frame: &mut Frame, app: &App, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(44), Constraint::Percentage(56)])
        .split(area);
    let scope = if app.history_all_projects {
        "all projects"
    } else {
        "current project"
    };
    let left_block = rounded_block(
        format!("History · {scope} ({}) · p — filter", app.history.len()),
        app.focus == Focus::Content,
    );
    let left_inner = left_block.inner(cols[0]);
    frame.render_widget(left_block, cols[0]);

    if app.history.is_empty() {
        frame.render_widget(
            Paragraph::new("No runs yet.\nRun a task in Chat or Team.")
                .style(th::panel_style().fg(th::MUTED))
                .wrap(Wrap { trim: true }),
            left_inner,
        );
    } else {
        let items: Vec<ListItem> = app
            .history
            .iter()
            .map(|r| {
                let badge = status_badge(r.status);
                let ts = format_timestamp(&r.started_at);
                let ts_short: String = ts.chars().skip(5).take(11).collect();
                ListItem::new(vec![
                    Line::from(vec![
                        Span::styled(
                            format!("{badge} "),
                            Style::default().fg(th::status_color(r.status)),
                        ),
                        Span::styled(ts_short, Style::default().fg(th::TEXT)),
                        Span::styled(
                            format!(" · {}", r.kind.label()),
                            th::muted_style().bg(th::PANEL),
                        ),
                    ]),
                    Line::styled(
                        format!("   {}", short_text(&r.task, 34)),
                        th::muted_style().bg(th::PANEL).fg(th::TEXT),
                    ),
                ])
            })
            .collect();
        let mut state = ListState::default()
            .with_selected(Some(app.history_selected.min(app.history.len() - 1)));
        frame.render_stateful_widget(
            List::new(items)
                .style(th::panel_style())
                .highlight_style(th::selected_style()),
            left_inner,
            &mut state,
        );
    }

    let right_block = rounded_block("Run record · d diff · PgUp/PgDn scroll".into(), false);
    let right_inner = right_block.inner(cols[1]);
    frame.render_widget(right_block, cols[1]);
    let mut lines = Vec::new();
    if let Some(rec) = app.history.get(app.history_selected) {
        lines.push(Line::styled(
            rec.id.clone(),
            th::accent_style().bg(th::PANEL),
        ));
        lines.push(Line::styled(
            format!(
                "{} · {} · duration {}",
                rec.status.label(),
                run_mode_label(rec),
                rec.duration_ms
                    .map(format_duration)
                    .unwrap_or_else(|| "—".into())
            ),
            Style::default()
                .fg(th::status_color(rec.status))
                .bg(th::PANEL),
        ));
        if let Some(base) = &rec.base_commit {
            lines.push(Line::styled(
                format!("  base {}", vynx_core::worktree::short_commit(base)),
                th::muted_style().bg(th::PANEL),
            ));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled("Task:", th::accent_style().bg(th::PANEL)));
        for raw in rec.task.lines().take(12) {
            lines.push(Line::styled(format!("  {raw}"), th::panel_style()));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled("Steps:", th::accent_style().bg(th::PANEL)));
        for s in &rec.steps {
            lines.push(Line::styled(
                format!(
                    " {} {}. {} · {} · {}",
                    status_badge(s.status),
                    s.index,
                    s.role,
                    s.agent,
                    s.status.label()
                ),
                Style::default()
                    .fg(th::status_color(s.status))
                    .bg(th::PANEL),
            ));
            if let Some(branch) = &s.worktree_branch {
                lines.push(Line::styled(
                    format!(
                        "   branch {}{}",
                        branch,
                        s.commit
                            .as_deref()
                            .map(|c| format!(" · commit {}", vynx_core::worktree::short_commit(c)))
                            .unwrap_or_default()
                    ),
                    th::muted_style().bg(th::PANEL).fg(th::CYAN),
                ));
                if let Some(wt) = &s.worktree_path {
                    lines.push(Line::styled(
                        format!("   worktree {}", short_text(wt, 80)),
                        th::muted_style().bg(th::PANEL),
                    ));
                }
            }
            if let Some(resp) = &s.final_response {
                for raw in resp.lines().take(16) {
                    lines.push(Line::styled(format!("   {raw}"), th::panel_style()));
                }
            }
            if let Some(err) = &s.error {
                lines.push(Line::styled(
                    format!("   error: {}", short_text(err, 180)),
                    Style::default().fg(th::RED).bg(th::PANEL),
                ));
            }
        }
        if let Some(merge) = &rec.merge {
            lines.push(Line::raw(""));
            for l in vynx_core::worktree::merge_report_lines(merge) {
                lines.push(Line::styled(l, th::panel_style().fg(th::TEXT)));
            }
        }
        lines.push(Line::raw(""));
        for l in changes_lines(&rec.changes).into_iter().take(8) {
            lines.push(Line::styled(l, th::muted_style().bg(th::PANEL)));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "  [d / Enter] view diff & conflicts",
            Style::default().fg(th::CYAN).bg(th::PANEL),
        ));
    } else {
        lines.push(Line::styled(
            "Select a run with ↑↓",
            th::muted_style().bg(th::PANEL),
        ));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(th::panel_style())
            .wrap(Wrap { trim: false })
            .scroll((app.history_scroll.min(u16::MAX as usize) as u16, 0)),
        right_inner,
    );
}

fn draw_trust(frame: &mut Frame, app: &App, area: Rect) {
    let block = rounded_block("Project trust".into(), app.focus == Focus::Content);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let (label, color) = trust_label(&app.trust_state);
    let mut lines = vec![
        Line::styled(
            app.project_display(),
            Style::default().fg(th::CYAN).add_modifier(Modifier::BOLD),
        ),
        Line::from(vec![
            Span::styled("Status: ", th::muted_style().bg(th::PANEL)),
            Span::styled(
                label,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::raw(""),
        Line::styled(
            "Permissions requested by local config:",
            th::accent_style().bg(th::PANEL),
        ),
    ];
    let perms = trust::requested_permissions(&app.project_cfg);
    if perms.is_empty() {
        lines.push(Line::styled(
            "  No elevated permissions — trust is not required.",
            Style::default().fg(th::GREEN).bg(th::PANEL),
        ));
    } else {
        for p in &perms {
            lines.push(Line::styled(format!("  • {p}"), th::panel_style()));
        }
    }
    match &app.trust_state {
        trust::TrustState::Changed { added, removed, .. } => {
            if !added.is_empty() {
                lines.push(Line::raw(""));
                lines.push(Line::styled(
                    "Added since approval:",
                    Style::default().fg(th::AMBER).bg(th::PANEL),
                ));
                for a in added {
                    lines.push(Line::styled(
                        format!("  + {a}"),
                        Style::default().fg(th::AMBER).bg(th::PANEL),
                    ));
                }
            }
            if !removed.is_empty() {
                for r in removed {
                    lines.push(Line::styled(
                        format!("  - {r}"),
                        th::muted_style().bg(th::PANEL),
                    ));
                }
            }
        }
        trust::TrustState::Trusted { record } => {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!("Approved at: {}", record.trusted_at),
                th::muted_style().bg(th::PANEL),
            ));
        }
        _ => {}
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(vec![
        Span::styled(
            " [g] ",
            Style::default().fg(th::GREEN).add_modifier(Modifier::BOLD),
        ),
        Span::styled("grant trust    ", th::panel_style()),
        Span::styled(
            "[x] ",
            Style::default().fg(th::RED).add_modifier(Modifier::BOLD),
        ),
        Span::styled("revoke trust", th::panel_style()),
    ]));
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .style(th::panel_style()),
        inner,
    );
}

fn draw_usage(frame: &mut Frame, app: &App, area: Rect) {
    let block = rounded_block(
        "Project token usage from history".into(),
        app.focus == Focus::Content,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let all = app.run_store.list().unwrap_or_default();
    let rows = aggregate_usage(&all, &app.project);
    let fmt = |n: u64, known: bool| if known { n.to_string() } else { "—".into() };

    let header = Row::new([
        "Agent", "Steps", "Tracked", "Input", "Output", "Total", "Cost",
    ])
    .style(th::accent_style().bg(th::PANEL));
    let table_rows: Vec<Row> = rows
        .iter()
        .map(|r| {
            let p = r.provider.unwrap_or(ProviderId::Codex);
            Row::new(vec![
                r.provider
                    .map(|p| p.title().to_string())
                    .unwrap_or_default(),
                r.steps.to_string(),
                r.known.to_string(),
                fmt(r.input, r.has_input),
                fmt(r.output, r.has_output),
                r.total.to_string(),
                r.cost
                    .map(|c| format!("${c:.4}"))
                    .unwrap_or_else(|| "—".into()),
            ])
            .style(th::panel_style().fg(th::provider_color(p)))
        })
        .collect();
    let widths = [
        Constraint::Length(12),
        Constraint::Length(7),
        Constraint::Length(9),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Min(10),
    ];
    let table_area = Rect {
        height: inner.height.saturating_sub(9),
        ..inner
    };
    frame.render_widget(
        Table::new(table_rows, widths)
            .header(header)
            .style(th::panel_style()),
        table_area,
    );

    let mut note_lines = vec![
        Line::styled(
            "Input token bars by agent:",
            th::muted_style().bg(th::PANEL),
        ),
        Line::styled(
            bar_for_usage(&rows, th::provider_color(ProviderId::Codex)),
            th::panel_style(),
        ),
        Line::styled(
            "Account quotas (r — refresh history & quotas):",
            th::accent_style().bg(th::PANEL),
        ),
    ];
    for provider in [ProviderId::Codex, ProviderId::Antigravity] {
        let summary = match app.quotas.get(&provider) {
            Some(super::app::QuotaView::Checking) => "checking…".to_string(),
            Some(super::app::QuotaView::Done(report)) => {
                let parts: Vec<String> = report
                    .windows
                    .iter()
                    .map(|w| w.format_summary(report.fetched_at))
                    .collect();
                match &report.plan {
                    Some(plan) => format!("{plan} · {}", parts.join(", ")),
                    None => parts.join(", "),
                }
            }
            Some(super::app::QuotaView::Error(err)) => short_text(err, 90),
            Some(super::app::QuotaView::Idle) | None => "press r to fetch quota".to_string(),
        };
        note_lines.push(Line::styled(
            format!("  {}: {summary}", provider.title()),
            th::panel_style().fg(th::provider_color(provider)),
        ));
    }
    note_lines.push(Line::styled(
        "\"—\" means the CLI did not report tokens. OpenCode does not expose account quota via CLI.",
        th::muted_style().bg(th::PANEL),
    ));

    let note_height = note_lines.len() as u16;
    let note_y = inner.y + inner.height.saturating_sub(note_height);
    let note_rect = Rect {
        x: inner.x,
        y: note_y,
        width: inner.width,
        height: note_height.min(inner.y + inner.height - note_y),
    };
    if inner.height >= 6 {
        frame.render_widget(
            Paragraph::new(note_lines).style(th::panel_style()),
            note_rect,
        );
    }
}

fn bar_for_usage(rows: &[super::app::ProviderUsageRow], _color: Color) -> String {
    let max_in = rows.iter().map(|r| r.input).max().unwrap_or(0).max(1);
    rows.iter()
        .map(|r| {
            let len = (r.input as f64 / max_in as f64 * 12.0).round() as usize;
            format!(
                "{:<8} {}",
                r.provider.map(|p| p.as_str()).unwrap_or(""),
                "█".repeat(len)
            )
        })
        .collect::<Vec<_>>()
        .join("   ")
}

fn draw_access(frame: &mut Frame, app: &App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(6), Constraint::Min(4)])
        .split(area);
    let block = rounded_block(
        "Live agent access check".into(),
        app.focus == Focus::Content,
    );
    let inner = block.inner(rows[0]);
    frame.render_widget(block, rows[0]);

    let mut cards = Vec::new();
    for p in ProviderId::ALL {
        let selected = app.access_provider == p;
        let marker = if selected { "▸ " } else { "  " };
        cards.push(Span::styled(
            format!("{marker}{}  ", p.title()),
            if selected {
                th::selected_style()
            } else {
                Style::default().fg(th::provider_color(p)).bg(th::PANEL)
            },
        ));
        cards.push(Span::styled("   ", Style::default().bg(th::PANEL)));
    }
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(cards),
            Line::styled(
                " ← → select agent · Enter start check (after confirmation)",
                th::muted_style().bg(th::PANEL),
            ),
            Line::styled(
                "Consumes quota: one short request in read-only mode.",
                Style::default().fg(th::AMBER).bg(th::PANEL),
            ),
        ])
        .style(th::panel_style()),
        inner,
    );

    let res_block = rounded_block("Check result".into(), false);
    let res_inner = res_block.inner(rows[1]);
    frame.render_widget(res_block, rows[1]);
    let mut lines = Vec::new();
    if let Some(run) = app
        .active_run
        .as_ref()
        .filter(|r| matches!(r.purpose, RunPurpose::AccessCheck(_)))
    {
        lines.push(Line::styled(
            format!(
                "{} Checking access… {:.0}s (Esc — cancel)",
                th::spinner_frame(app.tick),
                run.started.elapsed().as_secs_f64()
            ),
            Style::default().fg(th::CYAN).add_modifier(Modifier::BOLD),
        ));
        for f in run.feed.iter().take(6) {
            lines.push(Line::styled(
                format!("  {}", short_text(f, 120)),
                th::muted_style().bg(th::PANEL),
            ));
        }
    } else if let Some((status, summary, response)) = &app.access_result {
        lines.push(Line::styled(
            format!("{} · {}", status_badge(*status), status.label()),
            Style::default()
                .fg(th::status_color(*status))
                .add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::styled(summary.clone(), th::panel_style()));
        if !response.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                "Agent response:",
                th::accent_style().bg(th::PANEL),
            ));
            for raw in response.lines().take(10) {
                lines.push(Line::styled(
                    raw.to_string(),
                    Style::default().fg(th::GREEN).bg(th::PANEL),
                ));
            }
        }
    } else {
        lines.push(Line::styled(
            "No access check has been run in this project yet.",
            th::muted_style().bg(th::PANEL),
        ));
        lines.push(Line::styled(
            "Passing doctor ≠ signed in: this check sends a real request.",
            th::muted_style().bg(th::PANEL),
        ));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .style(th::panel_style()),
        res_inner,
    );
}

fn draw_project_switch(frame: &mut Frame, app: &App, area: Rect) {
    let block = rounded_block("Switch project".into(), app.focus == Focus::Content);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(5),
            Constraint::Min(3),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled("Current project:", th::muted_style().bg(th::PANEL)),
            Line::styled(
                app.project_display(),
                Style::default().fg(th::CYAN).add_modifier(Modifier::BOLD),
            ),
            Line::styled(
                "Enter the path to another project directory and press Enter.",
                th::panel_style(),
            ),
        ])
        .style(th::panel_style()),
        chunks[0],
    );
    draw_input_box(
        frame,
        chunks[1],
        "Project path · Enter — open".into(),
        &app.project_input,
        app.focus == Focus::Content,
        app.focus == Focus::Content,
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled("• Path input: absolute or relative to the current VYNX working directory.", th::muted_style().bg(th::PANEL)),
            Line::styled("• Trust for the new project is checked separately (tab 6) — never granted automatically.", th::muted_style().bg(th::PANEL)),
            Line::styled("• Config file: <project>/.vynx/config.json", th::muted_style().bg(th::PANEL)),
        ])
        .style(th::panel_style())
        .wrap(Wrap { trim: true }),
        chunks[2],
    );
}

fn draw_toast_bar(frame: &mut Frame, app: &App, area: Rect) {
    let line = if let Some((msg, is_err, _)) = app.active_toast() {
        Line::styled(
            format!(
                " {} {}",
                if *is_err { "!" } else { "✓" },
                short_text(msg, area.width.saturating_sub(4) as usize)
            ),
            Style::default()
                .bg(if *is_err {
                    Color::Rgb(69, 26, 35)
                } else {
                    Color::Rgb(20, 50, 44)
                })
                .fg(if *is_err { th::RED } else { th::GREEN })
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Line::styled(
            format!(
                " {} · {}",
                display_path(&app.project),
                if app.active_run.is_some() {
                    "agent running — Esc to stop"
                } else {
                    "ready"
                }
            ),
            th::muted_style(),
        )
    };
    frame.render_widget(Paragraph::new(line).style(th::base_style()), area);
}

fn draw_hotkey_bar(frame: &mut Frame, app: &App, area: Rect) {
    let text = match app.selected {
        0 => {
            " Enter send  Tab agent  F2 model  Ctrl+I worktree  /access mode  ↑↓ history  PgUp chat  Esc menu  Alt+1..9 tabs  ? help"
        }
        1 => {
            " Enter team  Ctrl+P parallel  Ctrl+M merge  Ctrl+X stop step  Ctrl+D diff  ↑↓ step  Esc stop all  ? help"
        }
        2 => " r re-check versions  8 (in menu) access check  F5 refresh all  Esc menu  ? help",
        3 => " ↑↓ field  ←→ value  Enter model picker  s save  g trust  Esc menu  ? help",
        4 => {
            " ↑↓ select run  d/Enter diff  PgUp/PgDn scroll  p all projects  r refresh  Esc menu  ? help"
        }
        5 => " g grant trust  x revoke trust  Esc menu  ? help",
        6 => " r refresh history  Esc menu  F5 re-check agents  ? help",
        7 => " ←→ select agent  Enter test access (quota)  Esc menu  ? help",
        8 => " Enter open path  Esc menu  Alt+1..9 tabs  ? help",
        _ => "",
    };
    frame.render_widget(
        Paragraph::new(text)
            .style(Style::default().bg(th::PANEL_ALT).fg(th::MUTED))
            .alignment(Alignment::Left),
        area,
    );
}

fn draw_modal(frame: &mut Frame, _app: &App, modal: &Modal, area: Rect) {
    match modal {
        Modal::Help => {
            let rect = centered_rect(78, 84, area);
            frame.render_widget(Clear, rect);
            let block = rounded_block("Hotkeys & features — VYNX 0.4.0".into(), true);
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            let lines = vec![
                Line::styled("Navigation", th::accent_style().bg(th::PANEL)),
                Line::raw("  ↑ / ↓ in sidebar — select item · Enter or → — focus section"),
                Line::raw("  Esc — return to sidebar, or quit from sidebar (q also quits)"),
                Line::raw("  Alt+1..Alt+9 — jump to any tab from any text input"),
                Line::raw(
                    "  1..9 — jump to tab when cursor is not in a text field · F1 or ? — help",
                ),
                Line::raw("  F5 — refresh agent statuses, trust, and history · Ctrl+C — stop/quit"),
                Line::raw(""),
                Line::styled(
                    "Chat (tab 1) — live runs inside the TUI",
                    th::accent_style().bg(th::PANEL),
                ),
                Line::raw("  Enter send task · ↑↓ prompt history · PgUp/PgDn scroll"),
                Line::raw(
                    "  Tab — switch agent (Codex → Antigravity → OpenCode) · F2 — pick model",
                ),
                Line::raw(
                    "  Ctrl+I — isolated worktree · /isolated [on|off]  /access  /team  /clear",
                ),
                Line::raw(
                    "  While an agent is running, Esc stops it (terminates the process tree).",
                ),
                Line::raw(""),
                Line::styled(
                    "Team (tab 2) — role pipeline & parallel worktrees",
                    th::accent_style().bg(th::PANEL),
                ),
                Line::raw("  Enter — start steps · Ctrl+P — toggle sequential / parallel"),
                Line::raw("  Ctrl+M — merge auto → manual → none (conflicting branches are kept)"),
                Line::raw("  ↑↓ — select step · Ctrl+X — cancel selected step · Esc — cancel all"),
                Line::raw("  Ctrl+D — view diff / conflicts of the last run"),
                Line::raw(""),
                Line::styled(
                    "History (tab 5) & Settings (tab 4)",
                    th::accent_style().bg(th::PANEL),
                ),
                Line::raw(
                    "  d or Enter — diff, branches, and conflicts of selected run · PgUp/PgDn scroll",
                ),
                Line::raw(
                    "  Pick models from the list with arrows; change step agents/access with ← →, [s] to save.",
                ),
                Line::raw(""),
                Line::styled(
                    "  Press Esc or Enter to return.",
                    Style::default().fg(th::AMBER),
                ),
            ];
            frame.render_widget(
                Paragraph::new(lines)
                    .style(th::panel_style())
                    .wrap(Wrap { trim: false }),
                inner,
            );
        }
        Modal::Model(picker) => {
            let rect = centered_rect(72, 74, area);
            frame.render_widget(Clear, rect);
            let block = rounded_block(
                format!("Models · {} ({})", picker.provider.title(), picker.hint()),
                true,
            );
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            if picker.manual_mode {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(4),
                        Constraint::Length(3),
                        Constraint::Min(2),
                    ])
                    .split(inner);
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::styled(
                            "Enter exact model name in CLI format:",
                            Style::default().fg(th::TEXT),
                        ),
                        Line::styled(picker.hint(), th::muted_style().bg(th::PANEL)),
                    ])
                    .style(th::panel_style()),
                    chunks[0],
                );
                draw_input_box(
                    frame,
                    chunks[1],
                    "Model ID".into(),
                    &picker.manual_input,
                    true,
                    true,
                );
                frame.render_widget(
                    Paragraph::new("Enter — apply · Esc — back to list")
                        .style(th::muted_style().bg(th::PANEL)),
                    chunks[2],
                );
            } else {
                let choices = picker.filtered_choices();
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Min(3),
                        Constraint::Length(3),
                    ])
                    .split(inner);
                let filter_block = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(th::BORDER))
                    .title(" Search / filter by name ")
                    .style(th::panel_style());
                let fi = filter_block.inner(chunks[0]);
                frame.render_widget(filter_block, chunks[0]);
                frame.render_widget(
                    Paragraph::new(format!("{}█", picker.filter))
                        .style(th::panel_style().fg(th::CYAN)),
                    fi,
                );
                let sel = picker.selected.min(choices.len().saturating_sub(1));
                let items: Vec<ListItem> = choices
                    .iter()
                    .map(|c| {
                        ListItem::new(Line::from(vec![
                            Span::styled(
                                format!(" {:<30} ", c.label),
                                Style::default().fg(th::TEXT),
                            ),
                            Span::styled(c.detail.clone(), th::muted_style().bg(th::PANEL)),
                        ]))
                    })
                    .collect();
                let mut state = ListState::default().with_selected(Some(sel));
                frame.render_stateful_widget(
                    List::new(items)
                        .style(th::panel_style())
                        .highlight_style(th::selected_style()),
                    chunks[1],
                    &mut state,
                );
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::styled(
                            "↑↓ select · Enter confirm · type to filter · Esc close",
                            th::muted_style().bg(th::PANEL),
                        ),
                        Line::styled(picker.hint(), th::muted_style().bg(th::PANEL)),
                    ])
                    .style(th::panel_style())
                    .wrap(Wrap { trim: true }),
                    chunks[2],
                );
            }
        }
        Modal::Confirm { title, lines, .. } => {
            let rect = centered_rect(62, 50, area);
            frame.render_widget(Clear, rect);
            let block = rounded_block(title.clone(), true);
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            let mut text: Vec<Line> = lines
                .iter()
                .flat_map(|l| wrap_text(l, inner.width.saturating_sub(2).max(8) as usize))
                .map(|l| Line::styled(format!(" {l}"), th::panel_style()))
                .collect();
            text.push(Line::raw(""));
            text.push(Line::from(vec![
                Span::styled(
                    " [Enter / y] Yes   ",
                    Style::default()
                        .fg(th::GREEN)
                        .bg(th::PANEL)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    " [Esc / n] Cancel ",
                    Style::default().fg(th::MUTED).bg(th::PANEL),
                ),
            ]));
            frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner);
        }
        Modal::Diff {
            title,
            lines,
            scroll,
        } => {
            let rect = centered_rect(88, 86, area);
            frame.render_widget(Clear, rect);
            let block = rounded_block(title.clone(), true);
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            let mut content: Vec<Line> = if lines.is_empty() {
                vec![Line::styled(
                    "No changes or conflicts in this run.",
                    th::muted_style().bg(th::PANEL),
                )]
            } else {
                lines
                    .iter()
                    .map(|l| {
                        let color = if l.contains("conflict") || l.starts_with('!') {
                            th::RED
                        } else if l.contains("Merge")
                            || l.contains("branch ")
                            || l.contains("branch:")
                        {
                            th::CYAN
                        } else if l.starts_with("---") || l.starts_with("+++") {
                            th::AMBER
                        } else if l.starts_with('+') {
                            th::GREEN
                        } else if l.starts_with('-') {
                            th::RED
                        } else {
                            th::TEXT
                        };
                        Line::styled(l.clone(), th::panel_style().fg(color))
                    })
                    .collect()
            };
            content.push(Line::raw(""));
            content.push(Line::styled(
                " ↑↓ / PgUp PgDn / Home End — scroll · Esc / Enter / q — close",
                Style::default().fg(th::AMBER).bg(th::PANEL),
            ));
            frame.render_widget(
                Paragraph::new(content)
                    .style(th::panel_style())
                    .wrap(Wrap { trim: false })
                    .scroll(((*scroll).min(u16::MAX as usize) as u16, 0)),
                inner,
            );
        }
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::canonical_project;
    use crate::tui::app::{App, Modal, StartTab};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::path::PathBuf;
    use vynx_core::{RunStore, new_run_id};

    #[test]
    fn all_tabs_and_modals_render_without_panic() {
        let root = std::env::temp_dir().join(format!("vynx-ui-test-{}", new_run_id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let project = canonical_project(&project).unwrap();
        let mut app = App::with_stores(
            project,
            StartTab::Home,
            root.join("trust.json"),
            RunStore::new(root.join("history")),
        )
        .unwrap();

        for size in [(120, 40), (90, 26), (60, 14)] {
            let backend = TestBackend::new(size.0, size.1);
            let mut terminal = Terminal::new(backend).unwrap();
            for tab in 0..9 {
                app.switch_menu(tab);
                terminal.draw(|f| draw(f, &app)).unwrap();
            }
            app.modal = Some(Modal::Help);
            terminal.draw(|f| draw(f, &app)).unwrap();
            app.modal = Some(Modal::Model(crate::tui::app::ModelPicker::new(
                ProviderId::Antigravity,
                crate::tui::app::ModelTarget::Session,
            )));
            terminal.draw(|f| draw(f, &app)).unwrap();
            app.modal = Some(Modal::Confirm {
                title: "Test".into(),
                lines: vec!["Hello world".into()],
                action: crate::tui::app::ConfirmAction::GrantTrust,
            });
            terminal.draw(|f| draw(f, &app)).unwrap();
            app.modal = Some(Modal::Diff {
                title: "Diff / conflicts".into(),
                lines: vec![
                    "Merge results: conflict (strategy auto)".into(),
                    "  conflict: src/main.rs".into(),
                    "--- a/src/main.rs".into(),
                    "+++ b/src/main.rs".into(),
                    "+ new line".into(),
                    "- old line".into(),
                ],
                scroll: 0,
            });
            terminal.draw(|f| draw(f, &app)).unwrap();
            app.modal = None;
        }
        let _ = PathBuf::from(".");
        std::fs::remove_dir_all(root).unwrap();
    }
}
