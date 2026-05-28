use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use crate::app::App;
use crate::model::chat::{ChatEntryKind, ChatModel};
use crate::markdown;
use crate::view::theme::*;

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return,
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(3)])
        .split(area);

    let mut lines: Vec<Line> = Vec::new();
    let mut line_offsets: Vec<usize> = Vec::new();

    for entry in chat.entries.iter_mut() {
        line_offsets.push(lines.len());

        if entry.text != entry.rendered || entry.cached_width != chunks[0].width {
            let mut entry_lines: Vec<Line> = Vec::new();
            let (prefix, color) = match entry.kind {
                ChatEntryKind::UserMessage => ("You", ACCENT),
                ChatEntryKind::AssistantToken => ("AI", SUCCESS),
                ChatEntryKind::ToolCall => ("Tool", WARN),
                ChatEntryKind::ToolSuccess => ("  OK", SUCCESS),
                ChatEntryKind::ToolError => ("  ERR", ERROR),
                ChatEntryKind::System => ("", MUTED),
            };

            if entry.kind == ChatEntryKind::AssistantToken {
                entry_lines.push(Line::from(Span::styled(
                    format!("[{prefix}] "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )));
                let avail = chunks[0].width.saturating_sub(2) as usize;
                markdown::render_markdown_into(&mut entry_lines, &entry.text, Some(avail));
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

            entry.cached_lines = entry_lines;
            entry.rendered = entry.text.clone();
            entry.cached_width = chunks[0].width;
        }

        lines.extend(entry.cached_lines.iter().cloned());
    }

    if line_offsets.is_empty() {
        let msg_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(BORDER))
            .title(" Chat ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));
        f.render_widget(Paragraph::new(Text::from("")).block(msg_block), chunks[0]);
        render_input(f, chat, app.thinking_wave_phase, chunks[1]);
        return;
    }

    let widget_lines = (chunks[0].height.saturating_sub(2)) as usize;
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
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .title(" Chat ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(
        Paragraph::new(Text::from(visible_lines))
            .block(msg_block)
            .wrap(Wrap { trim: false }),
        chunks[0],
    );

    render_input(f, chat, app.thinking_wave_phase, chunks[1]);
}

fn render_input(f: &mut Frame, chat: &ChatModel, thinking_wave_phase: f64, area: Rect) {
    let input_border = if chat.agent_busy { MUTED } else { ACCENT };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(input_border))
        .title(" Input ")
        .title_style(Style::default().fg(if chat.agent_busy { MUTED } else { ACCENT }));
    let input_line = if chat.agent_busy {
        let spinner = chat.thinking_anim
            .as_ref()
            .map(|a| a.current())
            .unwrap_or("⠸⠉");
        let phase = thinking_wave_phase;
        let spinner_spans: Vec<Span> = spinner.chars().enumerate().map(|(i, c)| {
            let angle = phase + i as f64 * 0.2;
            let shaped = angle + 0.35 * (2.0 * angle).sin();
            let w = (shaped.sin() + 1.0) * 0.5;
            let r = (90.0 + (245.0 - 90.0) * w) as u8;
            let g = (95.0 + (248.0 - 95.0) * w) as u8;
            let b = (105.0 + (250.0 - 105.0) * w) as u8;
            Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
        }).collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text.chars().enumerate().map(|(i, c)| {
                let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                let shaped = angle + 0.35 * (2.0 * angle).sin();
                let w = (shaped.sin() + 1.0) * 0.5;
                let r = (90.0 + (245.0 - 90.0) * w) as u8;
                let g = (95.0 + (248.0 - 95.0) * w) as u8;
                let b = (105.0 + (250.0 - 105.0) * w) as u8;
                Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
            }).collect::<Vec<_>>();
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.extend(text_spans);
            Line::from(spans)
        } else {
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.push(Span::raw(&chat.input));
            Line::from(spans)
        }
    } else {
        Line::from(Span::raw(&chat.input))
    };
    f.render_widget(
        Paragraph::new(Text::from(input_line)).block(input_block),
        area,
    );
}
