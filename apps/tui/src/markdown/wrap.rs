use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use crate::view::theme::theme;

/// Return the terminal display width of a character.
/// Emoji and full-width CJK chars → 2, normal ASCII → 1, zero-width → 0.
pub(super) fn char_width(ch: char) -> usize {
    ch.width().unwrap_or(0)
}

/// Return the terminal display width of a string slice.
pub(super) fn str_display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

pub(super) fn wrap_code_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let mut out = Vec::new();
    let mut current = Vec::new();
    let mut current_width = 0usize;

    for span in spans {
        let style = span.style;
        for ch in span.content.chars() {
            if ch == '\n' {
                out.push(chars_to_spans(std::mem::take(&mut current)));
                current_width = 0;
                continue;
            }

            current.push((ch, style));
            current_width += char_width(ch);
            if current_width >= width {
                out.push(chars_to_spans(std::mem::take(&mut current)));
                current_width = 0;
            }
        }
    }

    if !current.is_empty() || out.is_empty() {
        out.push(chars_to_spans(current));
    }

    out
}

pub(super) fn wrap_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![Line::from(spans)];
    }

    let cells = spans
        .into_iter()
        .flat_map(|span| {
            let style = span.style;
            span.content
                .chars()
                .map(move |ch| (ch, style))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    if cells.is_empty() {
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut current = Vec::new();
    let mut current_width = 0usize;
    let mut last_space: Option<usize> = None;

    for (ch, style) in cells {
        if ch == '\n' {
            lines.push(chars_to_line(std::mem::take(&mut current)));
            current_width = 0;
            last_space = None;
            continue;
        }

        current.push((ch, style));
        current_width += char_width(ch);
        if ch.is_whitespace() {
            last_space = Some(current.len() - 1);
        }

        if current_width > width {
            let split_at = last_space.unwrap_or_else(|| current.len().saturating_sub(1));
            let rest = current.split_off(split_at + usize::from(last_space.is_some()));
            let mut line_chars = std::mem::take(&mut current);
            trim_trailing_ws(&mut line_chars);
            lines.push(chars_to_line(line_chars));
            current = rest;
            trim_leading_ws(&mut current);
            current_width = current.iter().map(|(ch, _)| char_width(*ch)).sum();
            last_space = current
                .iter()
                .enumerate()
                .rev()
                .find(|(_, (ch, _))| ch.is_whitespace())
                .map(|(idx, _)| idx);
        }
    }

    if !current.is_empty() {
        trim_trailing_ws(&mut current);
        lines.push(chars_to_line(current));
    }

    lines
}

pub(super) fn wrap_code_line(line: &str, width: usize) -> Vec<String> {
    if line.is_empty() {
        return vec![String::new()];
    }

    let mut out = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;
    for ch in line.chars() {
        current.push(ch);
        current_width += char_width(ch);
        if current_width >= width {
            out.push(std::mem::take(&mut current));
            current_width = 0;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn chars_to_line(chars: Vec<(char, Style)>) -> Line<'static> {
    Line::from(chars_to_spans(chars))
}

fn chars_to_spans(chars: Vec<(char, Style)>) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (ch, style) in chars {
        if let Some(last) = spans.last_mut()
            && last.style == style
        {
            last.content.to_mut().push(ch);
            continue;
        }
        spans.push(Span::styled(ch.to_string(), style));
    }
    spans
}

fn trim_leading_ws(chars: &mut Vec<(char, Style)>) {
    let first_non_ws = chars
        .iter()
        .position(|(ch, _)| !ch.is_whitespace())
        .unwrap_or(chars.len());
    chars.drain(0..first_non_ws);
}

fn trim_trailing_ws(chars: &mut Vec<(char, Style)>) {
    while chars.last().is_some_and(|(ch, _)| ch.is_whitespace()) {
        chars.pop();
    }
}

pub(super) fn quote_prefix(depth: usize) -> Vec<Span<'static>> {
    if depth == 0 {
        return Vec::new();
    }

    let mut spans = Vec::new();
    for _ in 0..depth {
        spans.push(Span::styled("┃ ", Style::default().fg(theme().quote_bar)));
    }
    spans
}

pub(super) fn prefix_width(spans: &[Span<'static>]) -> usize {
    spans
        .iter()
        .flat_map(|span| span.content.chars())
        .map(char_width)
        .sum()
}

pub(super) fn spans_text_width(spans: &[Span<'static>]) -> usize {
    spans
        .iter()
        .flat_map(|span| span.content.chars())
        .filter(|ch| *ch != '\n')
        .map(char_width)
        .sum()
}
pub(super) fn trim_blank_edges(lines: &mut Vec<Line<'static>>) {
    while lines.first().is_some_and(|line| line.width() == 0) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.width() == 0) {
        lines.pop();
    }
}
