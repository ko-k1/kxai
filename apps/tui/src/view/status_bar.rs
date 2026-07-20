use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::app::App;
use crate::model::Mode;
use crate::view::theme::*;

fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    draw_info_line(f, chunks[0], app);
    draw_status_line(f, chunks[1], app);
}

fn draw_status_line(f: &mut Frame, area: Rect, app: &App) {
    let connected_color = if app.connected {
        theme().success
    } else {
        theme().warn
    };
    let mode_hint = if !app.connected && app.mode != Mode::Chat {
        match app.mode {
            Mode::ManualConnect => "[Tab] switch  [Enter] port  [p] path  [Esc] back",
            _ => "[r] retry now  [m] connection  [i] chat  [q] quit",
        }
    } else {
        match app.mode {
            Mode::TaskList => {
                "[j/k] nav  [Enter] detail  [n] new  [g] graph  [c] cancel  [r] refresh  [i] chat  [q] quit"
            }
            Mode::TaskDetail(_) => "[Esc] back  [g] graph  [c] cancel  [t] retry  [q] quit",
            Mode::Graph(_) => "[j/k] nav  [Enter] expand  [Esc] back",
            Mode::Submit => "[Tab] switch  [Enter] submit  [Esc] back",
            Mode::Chat => chat_mode_hint(app),
            Mode::ManualConnect => "[Tab] switch  [Enter] port  [p] path  [Esc] back",
        }
    };

    let connection_label = if app.connected {
        "Connected"
    } else if app.is_user_connecting() {
        "Connecting"
    } else {
        "Looking for daemon"
    };
    let status_message = app.status_message.trim();
    let mut status_spans = vec![
        Span::styled("●", Style::default().fg(connected_color)),
        Span::raw(" "),
        Span::styled(connection_label, Style::default().fg(connected_color)),
    ];
    if app.connected {
        let task_count = app.tasks.tasks.len();
        let running = app
            .tasks
            .tasks
            .iter()
            .filter(|t| t.state == "running" || t.state == "in_progress")
            .count();
        status_spans.extend([
            Span::raw(" | "),
            Span::styled(
                format!("Tasks: {task_count}"),
                Style::default().fg(theme().text),
            ),
            Span::raw(" | "),
            Span::styled(
                format!("Running: {running}"),
                Style::default().fg(theme().accent),
            ),
        ]);
    }
    status_spans.extend([
        Span::raw(" "),
        Span::styled(mode_hint, Style::default().fg(theme().muted)),
    ]);
    if app.connected && !status_message.is_empty() && status_message != connection_label {
        status_spans.push(Span::raw(" "));
        status_spans.push(Span::styled(
            status_message.to_string(),
            Style::default().fg(theme().muted),
        ));
    }
    let status = Line::from(status_spans);
    let block = Block::default().style(Style::default().bg(theme().surface).fg(theme().text));
    f.render_widget(Paragraph::new(status).block(block), area);
}

fn chat_mode_hint(app: &App) -> &'static str {
    let landing = app.chat_model().is_some_and(|chat| {
        chat.entries.is_empty()
            && !chat.agent_busy
            && chat.pending_confirmation.is_none()
            && !app.shell_pane_visible()
    });

    if landing {
        "[Enter] send  [Shift+Enter] new line  [Tab] agent  [/] commands  [$] shell  [F1] help  [Esc] back"
    } else {
        "[Enter] send  [Esc] back  [/] commands"
    }
}

fn draw_info_line(f: &mut Frame, area: Rect, app: &App) {
    let (tokens, max_tokens) = if let Some(chat) = app.chat_model() {
        (
            format_tokens(chat.token_usage),
            format_tokens(chat.max_tokens),
        )
    } else {
        (
            format_tokens(app.token_usage),
            format_tokens(app.max_tokens),
        )
    };

    let dir = &app.current_dir;
    let token_text = format!("{tokens} / {max_tokens} tokens");

    let left_width = dir.chars().count() as u16;
    let right_width = token_text.chars().count() as u16;

    let left = Span::styled(dir.clone(), Style::default().fg(theme().muted));
    let right = Span::styled(token_text, Style::default().fg(theme().muted));
    let padding = area.width.saturating_sub(left_width + right_width + 2);

    let line = if padding > 0 {
        Line::from(vec![left, Span::raw(" ".repeat(padding as usize)), right])
    } else {
        Line::from(vec![
            Span::styled(
                dir.chars()
                    .take(area.width.saturating_sub(right_width + 3) as usize)
                    .collect::<String>(),
                Style::default().fg(theme().muted),
            ),
            Span::raw(" "),
            right,
        ])
    };

    let block = Block::default().style(Style::default().bg(theme().surface).fg(theme().text));
    f.render_widget(Paragraph::new(line).block(block), area);
}
