use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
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
    // WHY by target: a remote daemon is not started here, so the local
    // `kotelid` hint would be wrong advice (I-048 S3).
    let mut lines = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled("● ", Style::default().fg(state_color)),
            Span::styled(
                if connecting {
                    "Connecting…"
                } else {
                    koteli_protocol::NOT_CONNECTED
                },
                Style::default()
                    .fg(state_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
    ];
    // WHY first: a daemon that answered and refused this client runs, so
    // starting one or waiting for a reconnect is wrong advice (I-101 M3).
    let refusal = (!connecting)
        .then(|| app.connection.refusal_sentence())
        .flatten();
    match (refusal, app.connection.remote.as_deref()) {
        (Some(refusal), _) => lines.push(Line::from(refusal)),
        (None, None) => lines.extend([
            Line::from("koteli can't reach kotelid."),
            Line::from("Start it in another terminal; reconnect is automatic."),
            Line::from(""),
            Line::from(vec![
                Span::styled("$ ", Style::default().fg(theme().muted)),
                Span::styled("kotelid", Style::default().fg(theme().success)),
            ]),
        ]),
        (None, Some(name)) => lines.extend([
            Line::from(format!("koteli can't reach remote daemon `{name}`.")),
            Line::from(format!(
                "{}; reconnect is automatic.",
                capitalize(&koteli_protocol::daemon_advice(Some(name)))
            )),
        ]),
    }
    lines.push(Line::from(""));
    lines.extend([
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
    let text = Text::from(lines);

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
    // WHY measured when refused: the daemon's reason and the advice wrap over
    // several rows, and the keys must stay in the box. Word wrap leaves a
    // few cells of each row empty, hence the narrower row and one spare.
    let height = match (!connecting)
        .then_some(app.connection.refused.as_deref())
        .flatten()
    {
        Some(refusal) => {
            let row = usize::from(width.saturating_sub(8).max(1));
            let rows = refusal.chars().count().div_ceil(row) + 1;
            area.height.min(8 + u16::try_from(rows).unwrap_or(u16::MAX))
        }
        None => area.height.min(12),
    };
    let area = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    clear(f, area);
    f.render_widget(
        Paragraph::new(text)
            .block(block)
            .centered()
            .wrap(Wrap { trim: true }),
        area,
    );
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

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
