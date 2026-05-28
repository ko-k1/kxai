use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::app::App;
use crate::model::Mode;
use crate::view::theme::*;

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let connected_color = if app.connected { SUCCESS } else { ERROR };
    let task_count = app.tasks.tasks.len();
    let running = app
        .tasks
        .tasks
        .iter()
        .filter(|t| t.state == "running" || t.state == "in_progress")
        .count();

    let mode_hint = match app.mode {
        Mode::TaskList => {
            "[j/k] nav  [Enter] detail  [n] new  [c] cancel  [r] refresh  [i] chat  [q] quit"
        }
        Mode::TaskDetail(_) => "[Esc] back  [c] cancel  [t] retry  [q] quit",
        Mode::Submit => "[Tab] switch  [Enter] submit  [Esc] back",
        Mode::Chat => "[Enter] send  [Esc] back  [/] commands",
    };

    let status = Line::from(vec![
        Span::styled("●", Style::default().fg(connected_color)),
        Span::raw(" "),
        Span::styled(
            if app.connected {
                "Connected"
            } else {
                "Disconnected"
            },
            Style::default().fg(connected_color),
        ),
        Span::raw(" | "),
        Span::styled(format!("Tasks: {task_count}"), Style::default().fg(TEXT)),
        Span::raw(" | "),
        Span::styled(format!("Running: {running}"), Style::default().fg(ACCENT)),
        Span::raw("  "),
        Span::styled(mode_hint, Style::default().fg(MUTED)),
        Span::raw("  "),
        Span::styled(&app.status_message, Style::default().fg(MUTED)),
    ]);

    let block = Block::default().style(Style::default().bg(SURFACE).fg(TEXT));
    f.render_widget(Paragraph::new(status).block(block), area);
}
