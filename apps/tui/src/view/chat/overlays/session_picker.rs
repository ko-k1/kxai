//! The session picker: its search or rename field, the session rows, and
//! the delete confirmation.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use crate::app::{SessionCatalogView, SessionListItem, short_session_id};
use crate::model::chat::ChatModel;
use crate::theme::*;

use crate::markdown::{ellipsize, ellipsize_title, pad_to_width, str_display_width};

use super::centered_window_start;

pub(super) fn render_session_picker(
    f: &mut Frame,
    chat: &mut ChatModel,
    session_picker_area: &mut Rect,
    catalog: &SessionCatalogView,
    area: Rect,
) {
    use ratatui::widgets::Wrap;

    let popup_area = crate::view::centered_rect(area, 70, 62);
    *session_picker_area = popup_area;
    let sessions = catalog.filtered(&chat.session_search);
    chat.clamp_session_picker_selection(sessions.len());

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Sessions ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    let (field_line, hint) = if let Some(rename) = chat.session_rename.as_ref() {
        (
            session_rename_line(&rename.input, popup_area.width.saturating_sub(4) as usize),
            "  Enter save · Esc cancel · ←/→ move · Home/End",
        )
    } else {
        (
            session_search_line(
                &chat.session_search,
                popup_area.width.saturating_sub(4) as usize,
            ),
            "  ↑/↓ move · Enter open · F2 rename · Ctrl+D delete · Esc close",
        )
    };
    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Session",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        field_line,
        Line::from(Span::styled(hint, Style::default().fg(theme().muted))),
        Line::from(""),
    ];

    // The list's first line, length, and chosen row, when it has rows.
    let mut list = None;
    if catalog.sessions.is_empty() {
        content.push(Line::from(Span::styled(
            "  No saved sessions",
            Style::default().fg(theme().muted),
        )));
    } else if sessions.is_empty() {
        content.push(Line::from(Span::styled(
            "  No matching sessions",
            Style::default().fg(theme().muted),
        )));
    } else {
        let selected = chat.session_picker_selection;

        let list_height = popup_area.height.saturating_sub(12).max(1) as usize;
        let start = centered_window_start(sessions.len(), selected, list_height);
        let end = (start + list_height).min(sessions.len());
        list = Some((content.len(), end - start, selected - start));

        for (idx, info) in sessions[start..end].iter().enumerate() {
            let actual_idx = start + idx;
            content.push(session_line(
                info,
                actual_idx == selected,
                Some(info.id) == catalog.current_id,
                popup_area.width.saturating_sub(6) as usize,
            ));
        }

        if sessions.len() > list_height {
            content.push(Line::from(Span::styled(
                format!("  {} of {}", selected + 1, sessions.len()),
                Style::default().fg(theme().muted),
            )));
        }

        let selected_info = sessions[selected];
        content.push(Line::from(""));
        content.push(Line::from(vec![
            Span::styled("  ID: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.id.to_string(),
                Style::default().fg(theme().text),
            ),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Model: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.model.clone(),
                Style::default().fg(theme().text),
            ),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Tokens: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.token_usage.to_string(),
                Style::default().fg(theme().text),
            ),
            Span::styled("  Updated: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.updated_label(),
                Style::default().fg(theme().text),
            ),
        ]));
    }

    let widest = content.iter().map(Line::width).max().unwrap_or(0);
    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
    if let Some((head, rows, chosen)) = list {
        super::fade_picker_rows(f, popup_area, widest, head, rows, chosen);
    }

    if let Some(session_id) = chat.pending_session_delete {
        render_session_delete_confirmation(f, session_id, catalog, area);
        return;
    }

    // The cells the text before each cursor fills: the rename cursor counts
    // `char`s, and a wide character fills two cells.
    let (prefix, cursor) = chat.session_rename.as_ref().map_or_else(
        || ("  Search: ", str_display_width(&chat.session_search)),
        |rename| {
            let end = rename
                .input
                .char_indices()
                .nth(rename.cursor)
                .map_or(rename.input.len(), |(at, _)| at);
            ("  Rename: ", str_display_width(&rename.input[..end]))
        },
    );
    let prefix_width = prefix.chars().count() as u16;
    let field_width = popup_area.width.saturating_sub(4 + prefix_width);
    let field_cursor = cursor.min(field_width as usize) as u16;
    let cursor_col = (popup_area.x + 1 + prefix_width + field_cursor)
        .min(popup_area.x + popup_area.width.saturating_sub(2));
    let cursor_row = (popup_area.y + 3).min(popup_area.y + popup_area.height.saturating_sub(2));
    f.set_cursor_position((cursor_col, cursor_row));
}

fn render_session_delete_confirmation(
    f: &mut Frame,
    session_id: uuid::Uuid,
    catalog: &SessionCatalogView,
    area: Rect,
) {
    let title = catalog
        .find(session_id)
        .map(SessionListItem::picker_title)
        .unwrap_or_else(|| session_id.to_string());
    let short_id = short_session_id(session_id);

    let popup_area = crate::view::centered_rect(area, 56, 24);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().warn))
        .title(" Delete session ")
        .title_style(
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        );

    let max_title_width = popup_area.width.saturating_sub(8) as usize;
    let content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Delete this session?",
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("  ", Style::default()),
            Span::styled(short_id, Style::default().fg(theme().muted)),
            Span::raw("  "),
            Span::styled(
                ellipsize_title(&title, max_title_width.max(12)),
                Style::default().fg(theme().text),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  y confirm · n/Esc cancel",
            Style::default().fg(theme().muted),
        )),
    ];

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn session_search_line(query: &str, max_width: usize) -> Line<'static> {
    let prefix = "  Search: ";
    let value_width = max_width.saturating_sub(prefix.chars().count());
    let value = ellipsize(query, value_width.max(1));
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(theme().muted)),
        Span::styled(value, Style::default().fg(theme().text)),
    ])
}

fn session_rename_line(title: &str, max_width: usize) -> Line<'static> {
    let prefix = "  Rename: ";
    let value_width = max_width.saturating_sub(prefix.chars().count());
    let value = ellipsize(title, value_width.max(1));
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(theme().muted)),
        Span::styled(value, Style::default().fg(theme().text)),
    ])
}

pub(super) fn session_line(
    info: &SessionListItem,
    selected: bool,
    is_current: bool,
    max_width: usize,
) -> Line<'static> {
    let marker = if is_current { "*" } else { " " };
    let title = ellipsize_title(&info.picker_title(), max_width.saturating_sub(36).max(12));
    let updated = info.updated_label();
    let style = if selected {
        Style::default().bg(theme().selected)
    } else {
        Style::default()
    };
    let title_style = if selected {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD)
            .add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD)
    };

    Line::from(vec![
        Span::styled(format!("  {marker} "), Style::default().fg(theme().muted)),
        Span::styled(
            format!("{:<8}", short_session_id(info.id)),
            Style::default().fg(theme().muted),
        ),
        Span::raw("  "),
        Span::styled(pad_to_width(title, 24), title_style),
        Span::raw("  "),
        // WHY before the counts and the date: a narrow list cuts the row's end.
        Span::styled(
            state_label(info),
            Style::default()
                .fg(if info.awaiting.is_some() {
                    theme().warn
                } else {
                    theme().accent
                })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{:>3} msg", info.message_count),
            Style::default().fg(theme().text),
        ),
        Span::raw("  "),
        Span::styled(info.agent.clone(), Style::default().fg(theme().muted)),
        Span::raw("  "),
        Span::styled(updated, Style::default().fg(theme().muted)),
    ])
    .style(style)
}

/// A row's mark while its turn runs, or waits on a prompt (ADR-0015).
fn state_label(info: &SessionListItem) -> String {
    match info.awaiting.as_deref() {
        Some(prompt) => format!("awaiting you: {prompt}  "),
        None if info.running => "running  ".to_owned(),
        None => String::new(),
    }
}
