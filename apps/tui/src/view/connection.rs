use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::app::App;
use crate::model::ManualConnectField;
use crate::theme::*;

pub(super) fn draw_disconnected(f: &mut Frame, area: Rect, app: &App) {
    let connecting = app.is_user_connecting();
    let state_color = if connecting {
        theme().accent
    } else {
        theme().warn
    };
    let key_style = Style::default()
        .fg(theme().accent)
        .add_modifier(Modifier::BOLD);
    let text = Text::from(vec![
        Line::from(""),
        Line::from(vec![
            Span::styled("● ", Style::default().fg(state_color)),
            Span::styled(
                if connecting {
                    "Connecting…"
                } else {
                    "Looking for daemon…"
                },
                Style::default()
                    .fg(state_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        Line::from("koteli can't reach kotelid."),
        Line::from("Start it in another terminal; reconnect is automatic."),
        Line::from(""),
        Line::from(vec![
            Span::styled("$ ", Style::default().fg(theme().muted)),
            Span::styled("kotelid", Style::default().fg(theme().success)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("r", key_style),
            Span::raw(" retry now     "),
            Span::styled("m", key_style),
            Span::raw(" connection options"),
        ]),
        Line::from(vec![
            Span::styled("q", key_style),
            Span::raw(" quit     "),
            Span::styled("Esc", key_style),
            Span::raw(" open chat"),
        ]),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().border))
        .title(" koteli ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    let width = area.width.min(64);
    let height = area.height.min(12);
    let area = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    clear(f, area);
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}

pub(super) fn draw_manual_connect(f: &mut Frame, area: Rect, app: &mut App) {
    let port_focused = app.connection.manual_focus == ManualConnectField::Port;
    let path_focused = app.connection.manual_focus == ManualConnectField::FilePath;

    let port_style = if port_focused {
        Style::default().fg(theme().accent)
    } else {
        Style::default()
    };

    let path_style = if path_focused {
        Style::default().fg(theme().accent)
    } else {
        Style::default()
    };

    let port_display = if app.connection.manual_port.is_empty() {
        "enter port (e.g. 42137)".to_string()
    } else {
        app.connection.manual_port.clone()
    };

    let path_display = if app.connection.manual_path.is_empty() {
        "enter path to daemon.json".to_string()
    } else {
        app.connection.manual_path.clone()
    };

    let text = Text::from(vec![
        Line::from(Span::styled(
            "Manual Connect\n\n",
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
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
        .border_style(Style::default().fg(theme().warn))
        .title(" Manual Connect ")
        .title_style(
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        );

    let area = super::centered_rect(area, 60, 40);
    clear(f, area);
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}
