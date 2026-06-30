pub mod chat;
pub mod status_bar;
pub mod submit;
pub mod tasks;
pub mod theme;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use crate::app::App;
use crate::model::{ManualConnectField, Mode};
use crate::view::theme::*;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(2)])
        .split(area);

    draw_body(f, chunks[0], app);
    self::status_bar::draw(f, chunks[1], app);
}

fn draw_body(f: &mut Frame, area: Rect, app: &mut App) {
    if !app.connected {
        if app.mode == Mode::ManualConnect {
            draw_manual_connect(f, area, app);
        } else {
            draw_disconnected(f, area);
        }
        return;
    }

    match &app.mode {
        Mode::TaskList => self::tasks::draw_task_list(f, area, app),
        Mode::TaskDetail(_) => self::tasks::draw_task_detail(f, area, app),
        Mode::Graph(_) => self::tasks::draw_graph(f, area, app),
        Mode::Submit => self::submit::draw(f, area, app),
        Mode::Chat => self::chat::draw(f, area, app),
        Mode::ManualConnect => draw_manual_connect(f, area, app),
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
        Span::raw("\n\n"),
        Span::styled("r", Style::default().fg(ACCENT)),
        Span::raw("  Retry connection (default port)\n"),
        Span::styled("m", Style::default().fg(ACCENT)),
        Span::raw("  Manual connect (port / daemon.json path)\n"),
        Span::styled("q", Style::default().fg(ERROR)),
        Span::raw("  Quit"),
    ]));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(WARN))
        .title(" Disconnected ")
        .title_style(Style::default().fg(WARN).add_modifier(Modifier::BOLD));

    let area = centered_rect(area, 60, 30);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}

fn draw_manual_connect(f: &mut Frame, area: Rect, app: &mut App) {
    let port_focused = app.manual_focus == ManualConnectField::Port;
    let path_focused = app.manual_focus == ManualConnectField::FilePath;

    let port_style = if port_focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default()
    };

    let path_style = if path_focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default()
    };

    let port_display = if app.manual_port.is_empty() {
        "enter port (e.g. 42137)".to_string()
    } else {
        app.manual_port.clone()
    };

    let path_display = if app.manual_path.is_empty() {
        "enter path to daemon.json".to_string()
    } else {
        app.manual_path.clone()
    };

    let text = Text::from(vec![
        Line::from(Span::styled(
            "Manual Connect\n\n",
            Style::default().fg(WARN).add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("Port: ", port_style),
            Span::raw(&port_display),
        ]),
        Line::from(Span::raw("")),
        Line::from(vec![
            Span::styled("Path: ", path_style),
            Span::raw(&path_display),
        ]),
        Line::from(Span::raw("")),
        Line::from(Span::raw("Tab  Switch field")),
        Line::from(Span::raw("Enter  Connect with port")),
        Line::from(Span::raw("p  Connect with path")),
        Line::from(Span::raw("Esc  Back")),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(WARN))
        .title(" Manual Connect ")
        .title_style(Style::default().fg(WARN).add_modifier(Modifier::BOLD));

    let area = centered_rect(area, 60, 40);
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
