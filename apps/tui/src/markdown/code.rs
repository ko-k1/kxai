use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::view::theme::theme;

use super::sanitize::strip_terminal_controls;
use super::wrap::{spans_text_width, wrap_code_spans};

pub(super) fn highlight_code_lines(
    code: &str,
    _lang: Option<&str>,
    content_width: usize,
) -> Vec<Vec<Span<'static>>> {
    let mut out = Vec::new();

    for raw_line in code.lines() {
        let spans = highlight_code_line_spans(raw_line, None, theme().code_bg);
        out.extend(wrap_code_spans(spans, content_width));
    }

    out
}

pub(crate) fn highlight_code_line_spans(
    code: &str,
    _lang: Option<&str>,
    bg: Color,
) -> Vec<Span<'static>> {
    vec![Span::styled(
        strip_terminal_controls(code),
        Style::default().fg(theme().code_label).bg(bg),
    )]
}

pub(super) fn code_block_width(code: &str, label: &str, max_width: usize) -> usize {
    let longest_code_line = code
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let content_width = longest_code_line + 4;
    let label_width = format!("─ {label} ").chars().count() + 2;

    content_width.max(label_width).max(8).min(max_width.max(4))
}

pub(super) fn code_block_label(label: &str, width: usize) -> String {
    let max_chars = width.saturating_sub(2);
    let label_text = format!("─ {label} ");
    if label_text.chars().count() <= max_chars {
        return label_text;
    }

    label_text.chars().take(max_chars).collect()
}

pub(super) fn code_pane_line(content: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let content_width = width.saturating_sub(4).max(1);
    let content_len = spans_text_width(&content).min(content_width);
    let pad = content_width.saturating_sub(content_len);
    let pane_style = Style::default().bg(theme().code_bg);

    let mut spans = vec![
        Span::styled("│", Style::default().fg(theme().code_border)),
        Span::styled(" ", pane_style),
    ];
    spans.extend(content);
    if pad > 0 {
        spans.push(Span::styled(" ".repeat(pad), pane_style));
    }
    spans.extend([
        Span::styled(" ", pane_style),
        Span::styled("│", Style::default().fg(theme().code_border)),
    ]);

    Line::from(spans)
}
