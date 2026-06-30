use chrono::{DateTime, Local, Utc};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::app::App;
use crate::markdown;
use crate::model::chat::{AgentType, ChatEntryKind, ChatModel};
use crate::session::{SessionInfo, SessionStore};
use crate::view::theme::*;

fn render_cache_key(text: &str, width: u16, mode: markdown::MarkdownRenderMode) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    width.hash(&mut hasher);
    mode.hash(&mut hasher);
    hasher.finish()
}

fn wrap_line(line: &Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    wrap_line_skip(line, max_width, true)
}

fn wrap_line_raw(line: &Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    wrap_line_skip(line, max_width, false)
}

fn wrap_line_skip(
    line: &Line<'static>,
    max_width: usize,
    skip_leading_ws: bool,
) -> Vec<Line<'static>> {
    let chars: Vec<(char, Style)> = line
        .spans
        .iter()
        .flat_map(|s| s.content.chars().map(|c| (c, s.style)))
        .collect();

    if chars.len() <= max_width && !chars.iter().any(|(c, _)| *c == '\n') {
        return vec![line.clone()];
    }

    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let raw_end = (start + max_width).min(chars.len());

        let mut nl_at = None;
        let end = if raw_end - start <= max_width {
            // Check for \n before raw_end
            let mut found = None;
            for i in start..raw_end {
                if chars[i].0 == '\n' {
                    found = Some(i);
                    break;
                }
            }
            if let Some(nl) = found {
                nl_at = Some(nl);
                nl
            } else {
                raw_end
            }
        } else {
            raw_end
        };

        let break_at = if nl_at.is_some() || end >= chars.len() {
            end
        } else {
            let mut pos = end;
            while pos > start && !chars[pos - 1].0.is_whitespace() {
                pos -= 1;
            }
            if pos > start { pos } else { end }
        };

        let mut spans: Vec<(String, Style)> = Vec::new();
        for &(ch, style) in &chars[start..break_at] {
            match spans.last_mut() {
                Some((t, s)) if *s == style => t.push(ch),
                _ => spans.push((ch.to_string(), style)),
            }
        }
        out.push(Line::from(
            spans
                .into_iter()
                .map(|(t, s)| Span::styled(t, s))
                .collect::<Vec<_>>(),
        ));

        start = break_at;
        if start < chars.len() && chars[start].0 == '\n' {
            start += 1;
        }
        if skip_leading_ws {
            while start < chars.len() && chars[start].0.is_whitespace() && chars[start].0 != '\n' {
                start += 1;
            }
        }
    }
    if chars.last().map(|(c, _)| *c) == Some('\n') {
        out.push(Line::from(Vec::<Span<'static>>::new()));
    }
    out
}

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return,
    };

    let input_inner = (area.width.saturating_sub(2) as usize).max(1);
    chat.last_input_width = input_inner;
    let input_wrapped = if chat.input.is_empty() {
        1
    } else {
        wrap_line_raw(&Line::from(Span::raw(chat.input.clone())), input_inner).len()
    };
    let input_height = (input_wrapped + 2)
        .min(area.height.saturating_sub(3) as usize)
        .max(3);
    let show_slash = chat.input.starts_with('/');

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(input_height as u16)])
        .split(area);

    let avail = (chunks[0].width.saturating_sub(3) as usize).max(1);
    let mut lines: Vec<Line> = Vec::new();
    let mut line_offsets: Vec<usize> = Vec::new();

    let agent_busy = chat.agent_busy;
    let last_assistant_idx = chat
        .entries
        .iter()
        .rposition(|entry| entry.kind == ChatEntryKind::AssistantToken);

    for (entry_idx, entry) in chat.entries.iter_mut().enumerate() {
        line_offsets.push(lines.len());

        let markdown_mode = if entry.kind == ChatEntryKind::AssistantToken
            && agent_busy
            && Some(entry_idx) == last_assistant_idx
        {
            markdown::MarkdownRenderMode::Streaming
        } else {
            markdown::MarkdownRenderMode::Final
        };
        let render_key = render_cache_key(&entry.text, chunks[0].width, markdown_mode);

        if entry.render_key != Some(render_key) || entry.cached_width != chunks[0].width {
            let mut entry_lines: Vec<Line> = Vec::new();
            let (prefix, color) = match entry.kind {
                ChatEntryKind::UserMessage => ("You", ACCENT),
                ChatEntryKind::AssistantToken => ("AI", SUCCESS),
                ChatEntryKind::ToolCall => ("Tool", WARN),
                ChatEntryKind::ToolSuccess => ("  OK", SUCCESS),
                ChatEntryKind::ToolError => ("  ERR", ERROR),
                ChatEntryKind::System => ("", MUTED),
                ChatEntryKind::ResponseFooter => ("", MUTED),
                ChatEntryKind::Separator => ("", MUTED),
            };

            if entry.kind == ChatEntryKind::AssistantToken {
                entry_lines.push(Line::from(Span::styled(
                    format!("[{prefix}] "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )));
                entry_lines.extend(markdown::render_markdown(
                    &entry.text,
                    markdown::MarkdownRenderOptions {
                        max_width: Some(avail),
                        mode: markdown_mode,
                    },
                ));
            } else if entry.kind == ChatEntryKind::Separator {
                if entry.text.is_empty() {
                    entry_lines.push(Line::from(Span::styled(
                        "─".repeat(avail),
                        Style::default().fg(MUTED),
                    )));
                } else {
                    let dashes = avail.saturating_sub(entry.text.len() + 1);
                    entry_lines.push(Line::from(vec![
                        Span::styled("─".repeat(dashes), Style::default().fg(MUTED)),
                        Span::raw(" "),
                        Span::styled(entry.text.clone(), Style::default().fg(MUTED)),
                    ]));
                }
            } else if entry.kind == ChatEntryKind::ResponseFooter {
                let parts: Vec<&str> = entry.text.split('|').collect();
                let agent_name = parts.first().copied().unwrap_or("");
                let rest: &[&str] = parts.get(1..).unwrap_or(&[]);
                let agent_color = AgentType::list()
                    .iter()
                    .find(|a| a.name() == agent_name)
                    .map(|a| a.color())
                    .unwrap_or(MUTED);
                let mut spans = vec![Span::styled(
                    agent_name.to_string(),
                    Style::default()
                        .fg(agent_color)
                        .add_modifier(Modifier::BOLD),
                )];
                for part in rest {
                    spans.push(Span::raw(" · "));
                    let is_error = part.starts_with("error") || *part == "interrupted";
                    if is_error {
                        spans.push(Span::styled(part.to_string(), Style::default().fg(ERROR)));
                    } else {
                        spans.push(Span::styled(part.to_string(), Style::default().fg(MUTED)));
                    }
                }
                entry_lines.push(Line::from(spans));
            } else if prefix.is_empty() {
                entry_lines.push(Line::from(Span::styled(
                    entry.text.clone(),
                    Style::default().fg(color),
                )));
            } else {
                entry_lines.push(Line::from(vec![
                    Span::styled(
                        format!("[{prefix}] "),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(entry.text.clone(), Style::default().fg(TEXT)),
                ]));
            }

            entry.cached_lines = if entry.kind == ChatEntryKind::AssistantToken {
                entry_lines
            } else {
                entry_lines
                    .into_iter()
                    .flat_map(|l| wrap_line(&l, avail))
                    .collect()
            };
            entry.render_key = Some(render_key);
            entry.cached_width = chunks[0].width;
        }

        lines.extend(entry.cached_lines.iter().cloned());
    }

    if line_offsets.is_empty() {
        let msg_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(BORDER))
            .title(" Chat ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));
        f.render_widget(Paragraph::new(Text::from("")).block(msg_block), chunks[0]);
        render_input(f, chat, app.thinking_wave_phase, chunks[1]);
        if show_slash {
            render_slash_pane(f, chat, app.thinking_wave_phase, chunks[1]);
        }
        return;
    }

    let status_h: u16 = if chat.agent_busy { 1 } else { 0 };
    let widget_lines = (chunks[0].height.saturating_sub(2).saturating_sub(status_h)) as usize;
    let max_scroll = lines.len().saturating_sub(widget_lines).max(0);
    if chat.auto_scroll {
        chat.scroll = max_scroll;
    } else {
        chat.scroll = chat.scroll.min(max_scroll);
    }
    if chat.scroll >= max_scroll {
        chat.auto_scroll = true;
    }
    let scroll_pos = chat.scroll;
    let entry_idx = line_offsets
        .iter()
        .rposition(|&o| o <= scroll_pos)
        .unwrap_or(0);
    let scroll_line = line_offsets[entry_idx];
    let scroll_line_end = line_offsets
        .get(entry_idx + 1)
        .copied()
        .unwrap_or(lines.len());
    let styled_lines: Vec<Line> = lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            if i >= scroll_line && i < scroll_line_end {
                line.style(Style::default().bg(SELECTED))
            } else {
                line
            }
        })
        .collect();

    let visible_lines: Vec<Line> = styled_lines
        .into_iter()
        .skip(scroll_pos)
        .take(widget_lines)
        .collect();

    let msg_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(BORDER))
        .title(" Chat ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    chat.max_scroll = max_scroll;
    f.render_widget(&msg_block, chunks[0]);

    let inner = msg_block.inner(chunks[0]);
    let has_scrollbar = max_scroll > 0;
    let inner_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(if has_scrollbar { 1 } else { 0 }),
        ])
        .split(inner);

    let raw_content_area = inner_chunks[0];
    let scrollbar_area = inner_chunks[if has_scrollbar { 1 } else { 0 }];

    chat.scrollbar_area = scrollbar_area;

    let (content_area, status_area) = if chat.agent_busy {
        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(raw_content_area);
        (parts[0], Some(parts[1]))
    } else {
        (raw_content_area, None)
    };

    f.render_widget(Paragraph::new(Text::from(visible_lines)), content_area);

    if let Some(status_rect) = status_area {
        let elapsed = chat
            .elapsed_while_thinking()
            .map(ChatModel::format_elapsed_short)
            .unwrap_or_else(|| "00:00".to_string());
        let left_text = if chat.is_interrupt_armed() {
            let remaining = chat
                .interrupt_arm_at
                .map(|t| {
                    let rem = 2.0 - t.elapsed().as_secs_f64();
                    if rem > 0.0 { rem } else { 0.0 }
                })
                .unwrap_or(0.0);
            format!("■ Esc {remaining:.1}s")
        } else {
            "■ Esc to interrupt".to_string()
        };
        let right_text = elapsed;
        let pad = status_rect
            .width
            .saturating_sub(left_text.len() as u16 + right_text.len() as u16 + 1);
        let status_line = Line::from(vec![
            Span::styled(left_text, Style::default().fg(WARN)),
            Span::raw(" ".repeat(pad as usize)),
            Span::styled(right_text, Style::default().fg(MUTED)),
        ]);
        f.render_widget(Paragraph::new(Text::from(vec![status_line])), status_rect);
    }

    if has_scrollbar {
        let track_h = scrollbar_area.height as usize;
        let total_lines = widget_lines + max_scroll;
        let thumb_h = 1.max(widget_lines * track_h / total_lines).min(track_h);
        let thumb_pos = (scroll_pos * track_h / max_scroll).min(track_h.saturating_sub(thumb_h));

        let mut scroll_lines: Vec<Line> = Vec::with_capacity(track_h);
        for i in 0..track_h {
            let ch = if i >= thumb_pos && i < thumb_pos + thumb_h {
                Span::styled(
                    "█",
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("█", Style::default().fg(BORDER))
            };
            scroll_lines.push(Line::from(ch));
        }
        f.render_widget(Paragraph::new(Text::from(scroll_lines)), scrollbar_area);
    }

    render_input(f, chat, app.thinking_wave_phase, chunks[1]);
    if show_slash {
        render_slash_pane(f, chat, app.thinking_wave_phase, chunks[1]);
    }

    if chat.show_help {
        render_help_overlay(f, chat, area);
    }

    if chat.show_agent_picker {
        render_agent_picker(f, chat, area);
    }

    if chat.show_session_picker {
        render_session_picker(f, chat, &app.session_store, area);
    }

    if chat.pending_confirmation.is_some() {
        render_confirmation_dialog(f, chat, area);
    }
}

fn render_confirmation_dialog(f: &mut Frame, chat: &mut ChatModel, area: Rect) {
    use ratatui::widgets::{Paragraph, Wrap};

    let pc = chat.pending_confirmation.as_ref().unwrap();

    let buttons = [
        " Allow once ",
        " Per-session ",
        " Allow on this dir ",
        " Ask agent ",
        " Deny ",
    ];

    let detail_lines: Vec<Line> = if pc.ask_mode {
        let text = if pc.ask_text.is_empty() {
            "Message for agent:".to_string()
        } else {
            pc.ask_text.clone()
        };
        vec![
            Line::from(Span::styled(
                format!("Tool: {}", pc.name),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(&pc.details, Style::default().fg(TEXT))),
            Line::from(""),
            Line::from(Span::styled(
                "Ask agent:",
                Style::default().fg(WARN).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(text, Style::default().fg(TEXT))),
            Line::from(""),
            Line::from(Span::styled(
                "Enter to send · Esc back",
                Style::default().fg(MUTED),
            )),
        ]
    } else {
        let mut lines = vec![
            Line::from(Span::styled(
                "Allow Destructive Tool?",
                Style::default().fg(WARN).add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                format!("Tool: {}", pc.name),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(&pc.details, Style::default().fg(TEXT))),
            Line::from(""),
        ];

        let mut button_line = Vec::new();
        for (i, label) in buttons.iter().enumerate() {
            let is_sel = i == pc.selection;
            let style = if is_sel {
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(ACCENT).bg(Color::Reset)
            };
            button_line.push(Span::styled(label.to_string(), style));
            button_line.push(Span::raw(" "));
        }
        lines.push(Line::from(button_line));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "↑↓/Tab select · Enter confirm · Esc deny",
            Style::default().fg(MUTED),
        )));
        lines
    };

    let max_w = detail_lines.iter().map(|l| l.width()).max().unwrap_or(40);
    let popup_w = ((max_w + 4) as u16).min(area.width.saturating_sub(4));
    let content_h = detail_lines.len() as u16 + 2;
    let popup_h = content_h.min(area.height.saturating_sub(2));

    let popup_area = Rect {
        x: area.x + (area.width.saturating_sub(popup_w)) / 2,
        y: area.y + (area.height.saturating_sub(popup_h)) / 2,
        width: popup_w,
        height: popup_h,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(WARN))
        .title(" Confirmation ")
        .title_style(Style::default().fg(WARN).add_modifier(Modifier::BOLD));

    f.render_widget(Clear, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(detail_lines))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn render_help_overlay(f: &mut Frame, chat: &mut ChatModel, area: Rect) {
    use ratatui::widgets::Wrap;

    fn hdr(s: &str) -> Line<'static> {
        Line::from(Span::styled(
            s.to_string(),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
    }
    fn k(k: &str, d: &str) -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {k:<14}"), Style::default().fg(ACCENT)),
            Span::styled(d.to_string(), Style::default().fg(TEXT)),
        ])
    }
    fn mutd(s: &str) -> Line<'static> {
        Line::from(Span::styled(s.to_string(), Style::default().fg(MUTED)))
    }

    let content = vec![
        Line::from(""),
        hdr(" Keyboard Shortcuts"),
        k("F1", "Toggle this help"),
        k("Esc", "Close help / Back to task list"),
        k("Enter", "Send message or command"),
        k("Shift+Enter", "New line"),
        k("Tab", "Complete / command"),
        k("↑ / ↓", "Navigate history / command list"),
        k("PgUp / PgDn", "Scroll chat"),
        Line::from(""),
        hdr(" Slash Commands"),
        k("/help", "Show this help"),
        k("/agent", "Select agent (build/plan/ask/refactor)"),
        k("/clear", "Clear conversation"),
        k("/exit", "Back to task list"),
        k("/retry", "Re-send last message"),
        k("/compact", "Compact conversation (keep 5)"),
        k("/cost", "Show token usage"),
        k("/model", "Show project info"),
        k("/session", "Open session picker"),
        Line::from(""),
        mutd(" Click anywhere or press Esc to close"),
    ];

    let popup_area = super::centered_rect(area, 52, 52);
    chat.help_area = popup_area;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(ACCENT))
        .title(" Help ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(Clear, popup_area);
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
        let desc_style = Style::default().fg(MUTED);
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
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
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
        "  ↑/↓ select · Enter confirm · Esc cancel",
        Style::default().fg(MUTED),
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
        .border_style(Style::default().fg(ACCENT))
        .title(" Agent ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(Clear, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn render_session_picker(f: &mut Frame, chat: &mut ChatModel, store: &SessionStore, area: Rect) {
    use ratatui::widgets::Wrap;

    let mut sessions: Vec<&SessionInfo> = store.sessions.iter().collect();
    sessions.sort_by_key(|info| info.updated_at);
    sessions.reverse();

    let popup_area = super::centered_rect(area, 70, 62);
    chat.session_picker_area = popup_area;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(ACCENT))
        .title(" Sessions ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Session",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "  Enter to load · Esc to close",
            Style::default().fg(MUTED),
        )),
        Line::from(""),
    ];

    if sessions.is_empty() {
        content.push(Line::from(Span::styled(
            "  No saved sessions",
            Style::default().fg(MUTED),
        )));
    } else {
        let selected = chat
            .session_picker_selection
            .min(sessions.len().saturating_sub(1));
        chat.session_picker_selection = selected;

        let list_height = popup_area.height.saturating_sub(11).max(1) as usize;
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
                Style::default().fg(MUTED),
            )));
        }

        let selected_info = sessions[selected];
        content.push(Line::from(""));
        content.push(Line::from(vec![
            Span::styled("  ID: ", Style::default().fg(MUTED)),
            Span::styled(selected_info.id.to_string(), Style::default().fg(TEXT)),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Model: ", Style::default().fg(MUTED)),
            Span::styled(selected_info.model.clone(), Style::default().fg(TEXT)),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Tokens: ", Style::default().fg(MUTED)),
            Span::styled(
                selected_info.token_usage.to_string(),
                Style::default().fg(TEXT),
            ),
            Span::styled("  Updated: ", Style::default().fg(MUTED)),
            Span::styled(
                format_ts(selected_info.updated_at),
                Style::default().fg(TEXT),
            ),
        ]));
    }

    f.render_widget(Clear, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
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
        Style::default().bg(SELECTED)
    } else {
        Style::default()
    };
    let title_style = if selected {
        Style::default()
            .fg(ACCENT)
            .add_modifier(Modifier::BOLD)
            .add_modifier(Modifier::REVERSED)
    } else {
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
    };

    Line::from(vec![
        Span::styled(format!("  {marker} "), Style::default().fg(MUTED)),
        Span::styled(
            format!("{:<8}", short_session_id(info.id)),
            Style::default().fg(MUTED),
        ),
        Span::raw("  "),
        Span::styled(format!("{title:<24}"), title_style),
        Span::raw("  "),
        Span::styled(
            format!("{:>3} msg", info.message_count),
            Style::default().fg(TEXT),
        ),
        Span::raw("  "),
        Span::styled(info.agent.clone(), Style::default().fg(MUTED)),
        Span::raw("  "),
        Span::styled(updated, Style::default().fg(MUTED)),
    ])
    .style(style)
}

fn session_title(info: &SessionInfo) -> String {
    let title = info.title.trim();
    if title.is_empty() {
        "Untitled".to_string()
    } else {
        title.to_string()
    }
}

fn short_session_id(id: uuid::Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

fn format_ts(ts: DateTime<Utc>) -> String {
    ts.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut out = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars && max_chars > 1 {
        out.pop();
        out.push('…');
    }
    out
}

fn render_slash_pane(f: &mut Frame, chat: &ChatModel, thinking_wave_phase: f64, input_area: Rect) {
    let cmd_pairs = [
        ("/help", "Show this help"),
        ("/agent", "Select agent (build/plan/ask/refactor)"),
        ("/clear", "Clear full chat log"),
        ("/exit", "Back to task list"),
        ("/retry", "Re-send last message"),
        ("/compact", "Compact conversation (keep 5)"),
        ("/cost", "Show token usage"),
        ("/model", "Show project info"),
        ("/session", "Open session picker"),
        ("/init", "Create ./koteli/ project config"),
    ];
    let trimmed = chat.input.trim();
    let matching: Vec<&(&str, &str)> = cmd_pairs
        .iter()
        .filter(|(cmd, _)| cmd.starts_with(trimmed))
        .collect();
    let no_match = trimmed.len() > 1 && matching.is_empty();
    let display: Vec<&(&str, &str)> = if no_match {
        cmd_pairs.iter().collect()
    } else {
        matching
    };
    let sel = chat.slash_selection.min(display.len().saturating_sub(1));
    let cmd_lines: Vec<Line> = display
        .iter()
        .enumerate()
        .map(|(i, (cmd, desc))| {
            let is_sel = i == sel;
            let cmd_style = if is_sel {
                Style::default()
                    .fg(ACCENT)
                    .add_modifier(Modifier::BOLD)
                    .add_modifier(Modifier::REVERSED)
            } else {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            };
            let desc_style = if is_sel {
                Style::default()
                    .fg(MUTED_LIGHT)
                    .add_modifier(Modifier::ITALIC)
            } else {
                Style::default().fg(MUTED)
            };
            let mut line = Line::from(vec![
                Span::styled(*cmd, cmd_style),
                Span::styled(format!("  {desc}"), desc_style),
            ]);
            if is_sel {
                line = line.style(Style::default().bg(SELECTED));
            }
            line
        })
        .collect();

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
                let shaped = angle + 0.35 * (2.0 * angle).sin();
                let w = (shaped.sin() + 1.0) * 0.5;
                let r = (90.0 + (245.0 - 90.0) * w) as u8;
                let g = (95.0 + (248.0 - 95.0) * w) as u8;
                let b = (105.0 + (250.0 - 105.0) * w) as u8;
                Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
            })
            .collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                    let shaped = angle + 0.35 * (2.0 * angle).sin();
                    let w = (shaped.sin() + 1.0) * 0.5;
                    let r = (90.0 + (245.0 - 90.0) * w) as u8;
                    let g = (95.0 + (248.0 - 95.0) * w) as u8;
                    let b = (105.0 + (250.0 - 105.0) * w) as u8;
                    Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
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
            Style::default().fg(ERROR),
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
        .border_style(Style::default().fg(ACCENT));

    f.render_widget(Clear, popup_area);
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

fn render_input(f: &mut Frame, chat: &ChatModel, thinking_wave_phase: f64, area: Rect) {
    let agent_color = chat.current_agent.color();
    let input_border = if chat.agent_busy { MUTED } else { agent_color };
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
        .title_style(Style::default().fg(if chat.agent_busy { MUTED } else { agent_color }));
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
                let shaped = angle + 0.35 * (2.0 * angle).sin();
                let w = (shaped.sin() + 1.0) * 0.5;
                let r = (90.0 + (245.0 - 90.0) * w) as u8;
                let g = (95.0 + (248.0 - 95.0) * w) as u8;
                let b = (105.0 + (250.0 - 105.0) * w) as u8;
                Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
            })
            .collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                    let shaped = angle + 0.35 * (2.0 * angle).sin();
                    let w = (shaped.sin() + 1.0) * 0.5;
                    let r = (90.0 + (245.0 - 90.0) * w) as u8;
                    let g = (95.0 + (248.0 - 95.0) * w) as u8;
                    let b = (105.0 + (250.0 - 105.0) * w) as u8;
                    Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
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
