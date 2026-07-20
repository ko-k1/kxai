use chrono::{DateTime, Utc};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use crate::model::chat::{ChatModel, SLASH_COMMANDS, displayed_slash_commands};
use crate::session::{SessionInfo, SessionStore};
use crate::view::theme::*;

use super::wrap_line_raw;

const SLASH_COMMAND_VISIBLE_ROWS: usize = 10;

fn thinking_color(angle: f64) -> Color {
    let shaped = angle + 0.35 * (2.0 * angle).sin();
    let weight = (shaped.sin() + 1.0) * 0.5;
    blend(theme().muted, theme().text, weight)
}

pub(super) fn render_chat_overlays(
    f: &mut Frame,
    chat: &mut ChatModel,
    store: &SessionStore,
    area: Rect,
) {
    if chat.show_help {
        render_help_overlay(f, chat, area);
    }

    if chat.show_agent_picker {
        render_agent_picker(f, chat, area);
    }

    if chat.show_theme_picker {
        render_theme_picker(f, chat, area);
    }

    if chat.show_session_picker {
        render_session_picker(f, chat, store, area);
    }
}

pub(super) fn should_show_slash_pane(chat: &ChatModel, shell_visible: bool) -> bool {
    should_show_slash_pane_for_state(
        &chat.input,
        chat.pending_confirmation.is_some(),
        shell_visible,
    )
}

fn should_show_slash_pane_for_state(
    input: &str,
    pending_confirmation: bool,
    shell_visible: bool,
) -> bool {
    !shell_visible && !pending_confirmation && input.starts_with('/')
}

fn render_help_overlay(f: &mut Frame, chat: &mut ChatModel, area: Rect) {
    use ratatui::widgets::Wrap;

    fn hdr(s: &str) -> Line<'static> {
        Line::from(Span::styled(
            s.to_string(),
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        ))
    }
    fn k(k: &str, d: &str) -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {k:<14}"), Style::default().fg(theme().accent)),
            Span::styled(d.to_string(), Style::default().fg(theme().text)),
        ])
    }
    fn mutd(s: &str) -> Line<'static> {
        Line::from(Span::styled(
            s.to_string(),
            Style::default().fg(theme().muted),
        ))
    }

    let mut content = vec![
        Line::from(""),
        hdr(" Keyboard Shortcuts"),
        k("F1", "Toggle this help"),
        k("Esc", "Close help / Back to task list"),
        k("Enter", "Send message or command"),
        k("Shift+Enter", "New line"),
        k("Tab", "Rotate agent (slash: complete command)"),
        k("↑ / ↓", "Navigate history / command list"),
        k("PgUp / PgDn", "Scroll chat"),
        Line::from(""),
        hdr(" Shell Pane"),
        k("$", "Open shell from empty input"),
        k("Ctrl+X", "Hide shell pane"),
        Line::from(""),
        hdr(" Slash Commands"),
    ];
    for cmd in SLASH_COMMANDS {
        content.push(k(cmd.name, cmd.description));
    }
    content.push(Line::from(""));
    content.push(mutd(" Click anywhere or press Esc to close"));

    let popup_area = super::super::centered_rect(area, 52, 52);
    chat.help_area = popup_area;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Help ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn render_agent_picker(f: &mut Frame, chat: &mut ChatModel, area: Rect) {
    use crate::model::chat::AgentType;
    use ratatui::widgets::Wrap;

    fn agent_line(agent: &AgentType, selected: bool, is_current: bool) -> Line<'static> {
        let name_style = if selected {
            Style::default()
                .fg(agent.color())
                .add_modifier(Modifier::BOLD)
                .add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
                .fg(agent.color())
                .add_modifier(Modifier::BOLD)
        };
        let desc_style = Style::default().fg(theme().muted);
        let indicator = if is_current {
            Span::styled(
                "■",
                Style::default()
                    .fg(agent.color())
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw(" ")
        };
        Line::from(vec![
            indicator,
            Span::raw(" "),
            Span::styled(format!("{:>8}", agent.name()), name_style),
            Span::styled("  ", Style::default()),
            Span::styled(agent.description(), desc_style),
        ])
    }

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Agent",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    for (i, agent) in AgentType::list().iter().enumerate() {
        content.push(agent_line(
            agent,
            i == chat.agent_picker_selection,
            *agent == chat.current_agent,
        ));
    }
    content.push(Line::from(""));
    content.push(Line::from(Span::styled(
        "  ↑/↓ or j/k select · Enter confirm · Esc cancel",
        Style::default().fg(theme().muted),
    )));

    let max_content_w = content.iter().map(|l| l.width()).max().unwrap_or(40);
    let popup_w = (max_content_w as u16 + 4).min(area.width.saturating_sub(2));
    let content_h = content.len() as u16 + 2;
    let popup_h = content_h.min(area.height.saturating_sub(2));
    let popup_area = Rect {
        x: area.x + (area.width.saturating_sub(popup_w)) / 2,
        y: area.y + (area.height.saturating_sub(popup_h)) / 2,
        width: popup_w,
        height: popup_h,
    };
    chat.agent_picker_area = popup_area;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Agent ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn theme_picker_line(
    name: &str,
    colors: Theme,
    selected: bool,
    is_current: bool,
    is_custom: bool,
) -> Line<'static> {
    let display_name = if name.len() > 14 {
        format!("{}…", &name[..13])
    } else {
        name.to_string()
    };
    let name_style = if selected {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD)
    };
    let indicator = if is_current {
        Span::styled(
            "■",
            Style::default()
                .fg(colors.accent)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::raw(" ")
    };

    Line::from(vec![
        indicator,
        Span::raw(" "),
        Span::styled(format!("{display_name:>14}"), name_style),
        Span::raw("  "),
        Span::styled(
            if is_custom { "custom  " } else { "built-in" },
            Style::default().fg(theme().muted),
        ),
        Span::raw("  "),
        Span::styled("▄▄", Style::default().fg(colors.accent)),
        Span::styled("▄▄", Style::default().fg(colors.success)),
        Span::styled("▄▄", Style::default().fg(colors.warn)),
        Span::styled("▄▄", Style::default().fg(colors.error)),
    ])
}

fn render_theme_picker(f: &mut Frame, chat: &ChatModel, area: Rect) {
    let selected = chat
        .theme_picker_selection
        .min(chat.theme_picker_items.len().saturating_sub(1));
    let visible_rows = area.height.saturating_sub(9).max(1) as usize;
    let start = selected
        .saturating_sub(visible_rows - 1)
        .min(chat.theme_picker_items.len().saturating_sub(visible_rows));
    let end = (start + visible_rows).min(chat.theme_picker_items.len());
    let active = chat
        .theme_picker_original
        .as_ref()
        .map(|(name, _)| name.clone())
        .unwrap_or_else(active_theme_name);
    let builtins = builtin_theme_names();

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Theme",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    for (index, (name, colors)) in chat.theme_picker_items[start..end].iter().enumerate() {
        content.push(theme_picker_line(
            name,
            *colors,
            start + index == selected,
            name == &active,
            !builtins.contains(&name.as_str()),
        ));
    }
    content.push(Line::from(""));
    content.push(Line::from(Span::styled(
        if chat.theme_picker_items.len() > visible_rows {
            format!(
                "  ↑/↓ j/k · Enter apply · Esc restore  {}/{}",
                selected.saturating_add(1),
                chat.theme_picker_items.len()
            )
        } else {
            "  ↑/↓ j/k · Enter apply · Esc restore".to_string()
        },
        Style::default().fg(theme().muted),
    )));

    let max_content_width = content.iter().map(Line::width).max().unwrap_or(40);
    let popup_width = (max_content_width as u16 + 4).min(area.width.saturating_sub(2));
    let popup_height = (content.len() as u16 + 2).min(area.height.saturating_sub(2));
    let popup_area = Rect {
        x: area.x + area.width.saturating_sub(popup_width) / 2,
        y: area.y + area.height.saturating_sub(popup_height) / 2,
        width: popup_width,
        height: popup_height,
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Theme ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn render_session_picker(f: &mut Frame, chat: &mut ChatModel, store: &SessionStore, area: Rect) {
    use ratatui::widgets::Wrap;

    let popup_area = super::super::centered_rect(area, 70, 62);
    chat.session_picker_area = popup_area;
    let sessions = chat.session_picker_sessions(&store.sessions);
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

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Session",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        session_search_line(
            &chat.session_search,
            popup_area.width.saturating_sub(4) as usize,
        ),
        Line::from(Span::styled(
            "  ↑/↓ move · Enter open · Ctrl+D delete · Esc close",
            Style::default().fg(theme().muted),
        )),
        Line::from(""),
    ];

    if store.sessions.is_empty() {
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
        let half = list_height / 2;
        let mut start = selected.saturating_sub(half);
        if start + list_height > sessions.len() {
            start = sessions.len().saturating_sub(list_height);
        }
        let end = (start + list_height).min(sessions.len());

        for (idx, info) in sessions[start..end].iter().enumerate() {
            let actual_idx = start + idx;
            content.push(session_line(
                info,
                actual_idx == selected,
                Some(info.id) == store.current_id,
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
                format_ts(selected_info.updated_at),
                Style::default().fg(theme().text),
            ),
        ]));
    }

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );

    if let Some(session_id) = chat.pending_session_delete {
        render_session_delete_confirmation(f, session_id, store, area);
        return;
    }

    let prefix_width = "  Search: ".chars().count() as u16;
    let search_width = popup_area.width.saturating_sub(4 + prefix_width);
    let search_cursor = chat
        .session_search
        .chars()
        .count()
        .min(search_width as usize) as u16;
    let cursor_col = (popup_area.x + 1 + prefix_width + search_cursor)
        .min(popup_area.x + popup_area.width.saturating_sub(2));
    let cursor_row = (popup_area.y + 3).min(popup_area.y + popup_area.height.saturating_sub(2));
    f.set_cursor_position((cursor_col, cursor_row));
}

fn render_session_delete_confirmation(
    f: &mut Frame,
    session_id: uuid::Uuid,
    store: &SessionStore,
    area: Rect,
) {
    let info = store.sessions.iter().find(|info| info.id == session_id);
    let title = info
        .map(session_title)
        .unwrap_or_else(|| session_id.to_string());
    let short_id = info
        .map(|info| short_session_id(info.id))
        .unwrap_or_else(|| short_session_id(session_id));

    let popup_area = super::super::centered_rect(area, 56, 24);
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
                truncate_chars(&title, max_title_width.max(12)),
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
    let value = truncate_chars(query, value_width.max(1));
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(theme().muted)),
        Span::styled(value, Style::default().fg(theme().text)),
    ])
}

fn session_line(
    info: &SessionInfo,
    selected: bool,
    is_current: bool,
    max_width: usize,
) -> Line<'static> {
    let marker = if is_current { "*" } else { " " };
    let title = truncate_chars(&session_title(info), max_width.saturating_sub(36).max(12));
    let updated = format_ts(info.updated_at);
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
        Span::styled(format!("{title:<24}"), title_style),
        Span::raw("  "),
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

fn session_title(info: &SessionInfo) -> String {
    ChatModel::session_picker_title(info)
}

fn short_session_id(id: uuid::Uuid) -> String {
    ChatModel::session_picker_short_id(id)
}

fn format_ts(ts: DateTime<Utc>) -> String {
    ChatModel::session_picker_timestamp(ts)
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut out = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars && max_chars > 1 {
        out.pop();
        out.push('…');
    }
    out
}

pub(super) fn render_slash_pane(
    f: &mut Frame,
    chat: &ChatModel,
    thinking_wave_phase: f64,
    input_area: Rect,
) {
    let (display, no_match) = displayed_slash_commands(&chat.input);
    let sel = chat.slash_selection.min(display.len().saturating_sub(1));
    let cmd_start = slash_command_window_start(display.len(), sel);
    let mut cmd_lines: Vec<Line> = display
        .iter()
        .enumerate()
        .skip(cmd_start)
        .take(SLASH_COMMAND_VISIBLE_ROWS)
        .map(|(i, cmd)| {
            let is_sel = i == sel;
            let cmd_style = if is_sel {
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD)
                    .add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD)
            };
            let desc_style = if is_sel {
                Style::default()
                    .fg(theme().muted_light)
                    .add_modifier(Modifier::ITALIC)
            } else {
                Style::default().fg(theme().muted)
            };
            let mut line = Line::from(vec![
                Span::styled(cmd.name, cmd_style),
                Span::styled(format!("  {}", cmd.description), desc_style),
            ]);
            if is_sel {
                line = line.style(Style::default().bg(theme().selected));
            }
            line
        })
        .collect();
    if display.len() > SLASH_COMMAND_VISIBLE_ROWS {
        let cmd_max_w = cmd_lines.iter().map(|l| l.width()).max().unwrap_or(0);
        let thumb_h = 1
            .max(SLASH_COMMAND_VISIBLE_ROWS * SLASH_COMMAND_VISIBLE_ROWS / display.len())
            .min(SLASH_COMMAND_VISIBLE_ROWS);
        let max_start = display.len() - SLASH_COMMAND_VISIBLE_ROWS;
        let thumb_pos = cmd_start * (SLASH_COMMAND_VISIBLE_ROWS - thumb_h) / max_start;
        for (row, line) in cmd_lines.iter_mut().enumerate() {
            line.spans
                .push(Span::raw(" ".repeat(cmd_max_w - line.width() + 1)));
            let style = if row >= thumb_pos && row < thumb_pos + thumb_h {
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme().border)
            };
            line.spans.push(Span::styled("█", style));
        }
    }

    let cmd_max_w = cmd_lines.iter().map(|l| l.width()).max().unwrap_or(0);
    let input_raw_w = chat
        .input
        .lines()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0);
    let inner_w = cmd_max_w
        .max(input_raw_w)
        .min(input_area.width.saturating_sub(2) as usize)
        .max(1);

    let input_lines = if chat.agent_busy {
        let spinner = chat
            .thinking_anim
            .as_ref()
            .map(|a| a.current())
            .unwrap_or("⠸⠉");
        let phase = thinking_wave_phase;
        let spinner_spans: Vec<Span> = spinner
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let angle = phase + i as f64 * 0.2;
                Span::styled(c.to_string(), Style::default().fg(thinking_color(angle)))
            })
            .collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                    Span::styled(c.to_string(), Style::default().fg(thinking_color(angle)))
                })
                .collect::<Vec<_>>();
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.extend(text_spans);
            vec![Line::from(spans)]
        } else {
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.push(Span::raw(chat.input.clone()));
            wrap_line_raw(&Line::from(spans), inner_w)
        }
    } else if chat.input.is_empty() {
        vec![Line::from(Span::raw(""))]
    } else {
        wrap_line_raw(&Line::from(Span::raw(chat.input.clone())), inner_w)
    };

    let sep = Line::from(Span::raw("─".repeat(inner_w)));

    let input_start_line = cmd_lines.len() + if no_match { 1 } else { 0 } + 1;

    let mut content = Vec::new();
    content.extend(cmd_lines);
    if no_match {
        content.push(Line::from(Span::styled(
            "  Command not found",
            Style::default().fg(theme().error),
        )));
    }
    content.push(sep);
    content.extend(input_lines.clone());

    let actual_max = content.iter().map(|l| l.width()).max().unwrap_or(0);
    let popup_w = (actual_max + 4).min(input_area.width as usize) as u16;
    let popup_h = (content.len() + 2) as u16;

    let popup_y = (input_area.y + input_area.height).saturating_sub(popup_h);

    let popup_area = Rect {
        x: input_area.x,
        y: popup_y,
        width: popup_w.max(4),
        height: popup_h,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent));

    clear(f, popup_area);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), popup_area);

    if !(chat.agent_busy && chat.input.is_empty()) {
        let prefix_chars = if chat.agent_busy {
            chat.thinking_anim
                .as_ref()
                .map(|a| a.current().chars().count())
                .unwrap_or(0)
                + 1
        } else {
            0
        };
        let visible_cursor = prefix_chars
            + chat.input[..chat.cursor]
                .chars()
                .filter(|&c| c != '\n')
                .count();
        let mut cursor_visual_line = input_lines.len().saturating_sub(1);
        let mut cursor_visual_col = input_lines.last().map(|l| l.width()).unwrap_or(0);
        let mut char_count = 0;
        for (i, line) in input_lines.iter().enumerate() {
            let line_chars: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
            if char_count + line_chars > visible_cursor {
                cursor_visual_line = i;
                cursor_visual_col = visible_cursor - char_count;
                break;
            }
            char_count += line_chars;
        }
        let cursor_row = popup_area.y + 1 + input_start_line as u16 + cursor_visual_line as u16;
        let cursor_col = (popup_area.x + 1 + cursor_visual_col as u16)
            .min(popup_area.x + popup_area.width.saturating_sub(2));
        f.set_cursor_position((cursor_col, cursor_row));
    }
}

fn slash_command_window_start(total: usize, selected: usize) -> usize {
    selected
        .saturating_sub(SLASH_COMMAND_VISIBLE_ROWS - 1)
        .min(total.saturating_sub(SLASH_COMMAND_VISIBLE_ROWS))
}

pub(super) fn render_input_with_focus(
    f: &mut Frame,
    chat: &ChatModel,
    thinking_wave_phase: f64,
    area: Rect,
    focused: bool,
) {
    let agent_color = chat.current_agent.color();
    let input_border = if !focused {
        theme().border
    } else if chat.agent_busy {
        theme().muted
    } else {
        agent_color
    };
    let title_text = chat.current_agent.name();
    let title_label = if chat.model_name.is_empty() {
        title_text.to_string()
    } else {
        format!("{title_text} ({})", chat.model_name)
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(input_border))
        .title(format!(" {title_label} "))
        .title_style(Style::default().fg(if !focused || chat.agent_busy {
            theme().muted
        } else {
            agent_color
        }));
    let input_inner = (area.width.saturating_sub(2) as usize).max(1);
    let input_lines: Vec<Line> = if chat.agent_busy {
        let spinner = chat
            .thinking_anim
            .as_ref()
            .map(|a| a.current())
            .unwrap_or("⠸⠉");
        let phase = thinking_wave_phase;
        let spinner_spans: Vec<Span> = spinner
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let angle = phase + i as f64 * 0.2;
                Span::styled(c.to_string(), Style::default().fg(thinking_color(angle)))
            })
            .collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                    Span::styled(c.to_string(), Style::default().fg(thinking_color(angle)))
                })
                .collect::<Vec<_>>();
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.extend(text_spans);
            vec![Line::from(spans)]
        } else {
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.push(Span::raw(chat.input.clone()));
            wrap_line_raw(&Line::from(spans), input_inner)
        }
    } else {
        wrap_line_raw(&Line::from(Span::raw(chat.input.clone())), input_inner)
    };
    f.render_widget(
        Paragraph::new(Text::from(input_lines.clone())).block(input_block),
        area,
    );

    if focused && !(chat.agent_busy && chat.input.is_empty()) {
        let prefix_chars = if chat.agent_busy {
            chat.thinking_anim
                .as_ref()
                .map(|a| a.current().chars().count())
                .unwrap_or(0)
                + 1
        } else {
            0
        };
        let visible_cursor = chat.input[..chat.cursor]
            .chars()
            .filter(|&c| c != '\n')
            .count()
            + prefix_chars;
        let mut cursor_visual_line = input_lines.len().saturating_sub(1);
        let mut cursor_visual_col = input_lines.last().map(|l| l.width()).unwrap_or(0);
        let mut char_count = 0;
        for (i, line) in input_lines.iter().enumerate() {
            let line_chars: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
            if char_count + line_chars > visible_cursor {
                cursor_visual_line = i;
                cursor_visual_col = visible_cursor - char_count;
                break;
            }
            char_count += line_chars;
        }
        let cursor_col =
            (area.x + 1 + cursor_visual_col as u16).min(area.x + area.width.saturating_sub(2));
        let cursor_row = area.y + 1 + cursor_visual_line as u16;
        f.set_cursor_position((cursor_col, cursor_row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_popup_is_hidden_while_confirmation_is_pending() {
        assert!(should_show_slash_pane_for_state("/ag", false, false));
        assert!(!should_show_slash_pane_for_state("/ag", true, false));
        assert!(!should_show_slash_pane_for_state("/ag", false, true));
    }

    #[test]
    fn slash_command_window_keeps_selection_in_ten_row_view() {
        assert_eq!(slash_command_window_start(14, 0), 0);
        assert_eq!(slash_command_window_start(14, 9), 0);
        assert_eq!(slash_command_window_start(14, 10), 1);
        assert_eq!(slash_command_window_start(14, 13), 4);
    }

    #[test]
    fn theme_picker_uses_agent_picker_selection_style() {
        let colors = preview_theme("ayu").unwrap();
        let line = theme_picker_line("ayu", colors, true, true, false);
        let long_line =
            theme_picker_line("theme-name-that-does-not-fit", colors, false, false, true);

        assert_eq!(line.spans[0].content, "■");
        assert_eq!(line.spans[2].style.fg, Some(theme().accent));
        assert!(line.spans[2].style.add_modifier.contains(Modifier::BOLD));
        assert!(
            line.spans[2]
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert!(line.spans[6..].iter().all(|span| span.content == "▄▄"));
        assert!(line.width() <= 36);
        assert!(long_line.width() <= 36);
        assert_eq!(long_line.spans[2].content, "theme-name-th…");
    }
}
