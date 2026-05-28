pub mod chat;
pub mod tasks;
pub mod submit;
pub mod status_bar;
pub mod theme;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use crate::app::App;
use crate::model::Mode;
use crate::view::theme::*;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(area);

    draw_body(f, chunks[0], app);
    self::status_bar::draw(f, chunks[1], app);
}

fn draw_body(f: &mut Frame, area: Rect, app: &mut App) {
    if !app.connected {
        draw_disconnected(f, area);
        return;
    }

    match &app.mode {
        Mode::TaskList => self::tasks::draw_task_list(f, area, app),
        Mode::TaskDetail(_) => self::tasks::draw_task_detail(f, area, app),
        Mode::Submit => self::submit::draw(f, area, app),
        Mode::Chat => self::chat::draw(f, area, app),
    }
}

fn draw_disconnected(f: &mut Frame, area: Rect) {
    let text = Text::from(Line::from(vec![
        Span::styled(
            "kxai Daemon Not Running\n\n",
            Style::default().fg(WARN).add_modifier(Modifier::BOLD),
        ),
        Span::raw("Start the daemon with: "),
        Span::styled("kxaid", Style::default().fg(ACCENT)),
        Span::raw("\nThen press "),
        Span::styled("r", Style::default().fg(ACCENT)),
        Span::raw(" to retry, or "),
        Span::styled("q", Style::default().fg(ERROR)),
        Span::raw(" to quit."),
    ]));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(WARN))
        .title(" Disconnected ")
        .title_style(Style::default().fg(WARN).add_modifier(Modifier::BOLD));

    let area = centered_rect(area, 60, 30);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}

fn centered_rect(r: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let popup = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((100 - percent_y) / 2 * r.height / 100),
            Constraint::Min(1),
            Constraint::Length((100 - percent_y) / 2 * r.height / 100),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length((100 - percent_x) / 2 * r.width / 100),
            Constraint::Min(1),
            Constraint::Length((100 - percent_x) / 2 * r.width / 100),
        ])
        .split(popup[1])[1]
}
