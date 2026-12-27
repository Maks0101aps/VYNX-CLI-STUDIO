//! VYNX brand palette (deep graphite + electric violet + cyan).
use ratatui::style::{Color, Modifier, Style};

use vynx_core::{ProviderId, RunStatus};

pub const BG: Color = Color::Rgb(11, 14, 20);
pub const PANEL: Color = Color::Rgb(17, 21, 31);
pub const PANEL_ALT: Color = Color::Rgb(23, 28, 41);
pub const BORDER: Color = Color::Rgb(43, 52, 74);
pub const BORDER_ACCENT: Color = Color::Rgb(139, 92, 246);
pub const TEXT: Color = Color::Rgb(229, 231, 235);
pub const MUTED: Color = Color::Rgb(139, 147, 167);
pub const VIOLET: Color = Color::Rgb(167, 139, 250);
pub const CYAN: Color = Color::Rgb(34, 211, 238);
pub const GREEN: Color = Color::Rgb(52, 211, 153);
pub const AMBER: Color = Color::Rgb(251, 191, 36);
pub const RED: Color = Color::Rgb(248, 113, 113);

pub const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner_frame(tick: usize) -> &'static str {
    SPINNER[tick % SPINNER.len()]
}

pub fn base_style() -> Style {
    Style::default().bg(BG).fg(TEXT)
}

pub fn panel_style() -> Style {
    Style::default().bg(PANEL).fg(TEXT)
}

pub fn accent_style() -> Style {
    Style::default().fg(VIOLET).add_modifier(Modifier::BOLD)
}

pub fn muted_style() -> Style {
    Style::default().fg(MUTED).bg(BG)
}

pub fn selected_style() -> Style {
    Style::default()
        .bg(Color::Rgb(49, 38, 89))
        .fg(Color::White)
        .add_modifier(Modifier::BOLD)
}

pub fn provider_color(provider: ProviderId) -> Color {
    match provider {
        ProviderId::Codex => CYAN,
        ProviderId::Antigravity => VIOLET,
        ProviderId::Opencode => AMBER,
        ProviderId::Claude => GREEN,
        ProviderId::Workbuddy => Color::Rgb(96, 165, 250),
        ProviderId::Zcode => Color::Rgb(56, 189, 248),
        ProviderId::Kimi => Color::Rgb(244, 114, 182),
        ProviderId::Qwen => Color::Rgb(129, 140, 248),
        ProviderId::Copilot => Color::Rgb(192, 132, 252),
        ProviderId::Aider => Color::Rgb(74, 222, 128),
        ProviderId::Cline => Color::Rgb(45, 212, 191),
        ProviderId::Goose => Color::Rgb(251, 146, 60),
        ProviderId::Vibe => Color::Rgb(249, 115, 22),
        ProviderId::Roo => Color::Rgb(168, 85, 247),
        ProviderId::Kilo => Color::Rgb(250, 204, 21),
    }
}

pub fn status_color(status: RunStatus) -> Color {
    match status {
        RunStatus::Succeeded => GREEN,
        RunStatus::Failed => RED,
        RunStatus::Cancelled => AMBER,
        RunStatus::Running => CYAN,
        RunStatus::Pending => MUTED,
    }
}
