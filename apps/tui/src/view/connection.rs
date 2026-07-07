use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use crate::app::App;
use crate::model::ManualConnectField;
use crate::view::theme::*;

pub(super) fn draw_disconnected(f: &mut Frame, area: Rect) {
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

    let area = super::centered_rect(area, 60, 30);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}

pub(super) fn draw_manual_connect(f: &mut Frame, area: Rect, app: &mut App) {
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

    let area = super::centered_rect(area, 60, 40);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}
