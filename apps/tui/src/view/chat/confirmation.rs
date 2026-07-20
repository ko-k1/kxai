use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::model::chat::{ChatModel, PendingConfirmation};
use crate::view::theme::*;

use super::wrap_line_raw;

pub(super) fn confirmation_pane_height(chat: &ChatModel, area: Rect, input_height: u16) -> u16 {
    let Some(pc) = chat.pending_confirmation.as_ref() else {
        return 0;
    };

    let available = area.height.saturating_sub(input_height).saturating_sub(1);
    if available < 3 {
        return 0;
    }

    let content_width = area.width.saturating_sub(2).max(1) as usize;
    let max_content_height = 7;
    let desired =
        (confirmation_lines(pc, content_width, max_content_height).len() as u16 + 2).clamp(3, 9);
    desired.min(available)
}

pub(super) fn render_confirmation_pane(f: &mut Frame, chat: &ChatModel, area: Rect) {
    let Some(pc) = chat.pending_confirmation.as_ref() else {
        return;
    };

    let title = if pc.ask_mode {
        " Ask agent "
    } else {
        " Destructive command required "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().warn))
        .title(title)
        .title_style(
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        );

    let content_width = area.width.saturating_sub(2).max(1) as usize;
    let content_height = area.height.saturating_sub(2) as usize;
    let lines = confirmation_lines(pc, content_width, content_height);

    f.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
}

fn clip_line(line: Line<'static>, max_width: usize) -> Line<'static> {
    let max_width = max_width.max(1);
    let mut remaining = max_width;
    let mut spans = Vec::new();

    for span in line.spans {
        if remaining == 0 {
            break;
        }

        let clipped: String = span.content.chars().take(remaining).collect();
        let used = clipped.chars().count();
        if used > 0 {
            spans.push(Span::styled(clipped, span.style));
            remaining = remaining.saturating_sub(used);
        }
    }

    Line::from(spans)
}

fn truncated_line_marker(line: Line<'static>, max_width: usize) -> Line<'static> {
    let max_width = max_width.max(1);
    let marker = if max_width >= 3 { "..." } else { "." };
    let marker_width = marker.chars().count().min(max_width);
    let prefix_width = max_width.saturating_sub(marker_width);
    let mut spans = if prefix_width > 0 {
        clip_line(line, prefix_width).spans
    } else {
        Vec::new()
    };
    spans.push(Span::styled(
        marker.chars().take(marker_width).collect::<String>(),
        Style::default().fg(theme().muted),
    ));
    Line::from(spans)
}

fn truncate_lines(
    mut lines: Vec<Line<'static>>,
    max_lines: usize,
    max_width: usize,
) -> Vec<Line<'static>> {
    if max_lines == 0 {
        return Vec::new();
    }
    if lines.len() > max_lines {
        let last = truncated_line_marker(lines[max_lines - 1].clone(), max_width);
        lines.truncate(max_lines);
        lines[max_lines - 1] = last;
    }
    lines
}

fn wrapped_confirmation_text(text: String, style: Style, max_width: usize) -> Vec<Line<'static>> {
    let max_width = max_width.max(1);
    wrap_line_raw(&Line::from(Span::styled(text, style)), max_width)
        .into_iter()
        .map(|line| clip_line(line, max_width))
        .collect()
}

fn confirmation_help_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    let help = if pc.ask_mode {
        "Enter to send · Esc back"
    } else {
        "hjkl/Tab · Enter confirm · Esc deny"
    };
    clip_line(
        Line::from(Span::styled(help, Style::default().fg(theme().muted))),
        max_width,
    )
}

fn confirmation_tool_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    clip_line(
        Line::from(Span::styled(
            format!("Tool: {}", pc.name),
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        max_width,
    )
}

fn confirmation_button_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    let buttons = [
        " Allow once ",
        " Per-session ",
        " Allow on this dir ",
        " Ask agent ",
        " Deny ",
    ];

    let mut button_line = Vec::new();
    for (i, label) in buttons.iter().enumerate() {
        let is_sel = i == pc.selection;
        let style = if is_sel {
            Style::default()
                .fg(theme().background)
                .bg(theme().accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme().accent).bg(theme().background)
        };
        button_line.push(Span::styled(label.to_string(), style));
        if i + 1 < buttons.len() {
            button_line.push(Span::raw("  "));
        }
    }

    clip_line(Line::from(button_line), max_width)
}

fn confirmation_lines(
    pc: &PendingConfirmation,
    max_width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    if max_lines == 0 {
        return Vec::new();
    }

    let max_width = max_width.max(1);

    if pc.ask_mode {
        let text = if pc.ask_text.is_empty() {
            "Message agent:".to_string()
        } else {
            pc.ask_text.clone()
        };

        let controls = if max_lines == 1 {
            vec![confirmation_help_line(pc, max_width)]
        } else if max_lines == 2 {
            let text_line =
                wrapped_confirmation_text(text, Style::default().fg(theme().text), max_width)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| Line::from(""));
            vec![text_line, confirmation_help_line(pc, max_width)]
        } else {
            let text_line =
                wrapped_confirmation_text(text, Style::default().fg(theme().text), max_width)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| Line::from(""));
            vec![
                clip_line(
                    Line::from(Span::styled(
                        "Ask agent:",
                        Style::default()
                            .fg(theme().warn)
                            .add_modifier(Modifier::BOLD),
                    )),
                    max_width,
                ),
                text_line,
                confirmation_help_line(pc, max_width),
            ]
        };

        let mut body = Vec::new();
        let body_limit = max_lines.saturating_sub(controls.len());
        if body_limit > 0 {
            body.push(confirmation_tool_line(pc, max_width));
        }
        let details_limit = body_limit.saturating_sub(body.len());
        body.extend(truncate_lines(
            wrapped_confirmation_text(
                pc.details.clone(),
                Style::default().fg(theme().text),
                max_width,
            ),
            details_limit,
            max_width,
        ));

        body.extend(controls);
        return body;
    }

    let controls = if max_lines == 1 {
        vec![confirmation_button_line(pc, max_width)]
    } else {
        vec![
            confirmation_button_line(pc, max_width),
            confirmation_help_line(pc, max_width),
        ]
    };

    let body_limit = max_lines.saturating_sub(controls.len());
    let mut lines = Vec::new();
    if body_limit > 0 {
        lines.push(clip_line(
            Line::from(Span::styled(
                "Allow destructive tool?",
                Style::default()
                    .fg(theme().warn)
                    .add_modifier(Modifier::BOLD),
            )),
            max_width,
        ));
    }
    if lines.len() < body_limit {
        lines.push(confirmation_tool_line(pc, max_width));
    }
    let details_limit = body_limit.saturating_sub(lines.len());
    lines.extend(truncate_lines(
        wrapped_confirmation_text(
            pc.details.clone(),
            Style::default().fg(theme().text),
            max_width,
        ),
        details_limit,
        max_width,
    ));
    if lines.len() < body_limit {
        lines.push(Line::from(""));
    }
    lines.extend(controls);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("")
    }

    fn lines_text(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(line_text).collect()
    }

    fn pending_confirmation_for_test(details: &str, ask_mode: bool) -> PendingConfirmation {
        let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
        PendingConfirmation {
            details: details.to_string(),
            name: "run_command".to_string(),
            response_tx,
            selection: 0,
            ask_text: String::new(),
            ask_mode,
            koteli_path: std::path::PathBuf::new(),
        }
    }

    #[test]
    fn confirmation_lines_keep_buttons_visible_for_long_multiline_command() {
        let pc = pending_confirmation_for_test(
            "powershell -NoProfile -Command \"Remove-Item -Recurse -Force C:\\very\\long\\directory\\name\\with\\many\\segments\"\nsecond destructive line that should be clipped",
            false,
        );

        let lines = confirmation_lines(&pc, 32, 5);
        let text = lines_text(&lines).join("\n");

        assert!(lines.len() <= 5);
        assert!(lines.iter().all(|line| line.width() <= 32));
        assert!(text.contains("Allow once"));
        assert!(text.contains("Enter confirm"));
    }

    #[test]
    fn ask_confirmation_lines_keep_send_hint_visible_for_long_command() {
        let pc = pending_confirmation_for_test(
            "rm -rf target/some/really/long/path/that/wraps\nand another line",
            true,
        );

        let lines = confirmation_lines(&pc, 28, 4);
        let text = lines_text(&lines).join("\n");

        assert!(lines.len() <= 4);
        assert!(lines.iter().all(|line| line.width() <= 28));
        assert!(text.contains("Enter to send"));
    }
}
