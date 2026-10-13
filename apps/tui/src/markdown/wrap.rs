use ratatui::buffer::CellWidth;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::theme;

/// One grapheme cluster plus its style: the unit ratatui places on screen.
type Cell = (String, Style);

/// Return the terminal cells one grapheme cluster occupies.
///
/// WHY: ratatui lays text out one grapheme cluster at a time and sizes each
/// with `CellWidth`. Summing per-`char` widths instead over-counts modifier,
/// ZWJ and flag sequences (`👍🏽` = 4, `👨‍👩‍👧` = 6) and pulls padded borders
/// out of line, so every measurement here uses ratatui's own rule.
pub(super) fn grapheme_width(grapheme: &str) -> usize {
    // INVARIANT: ratatui drops graphemes containing control characters
    // (`Span::styled_graphemes`), so they occupy no cells.
    if grapheme.contains(char::is_control) {
        return 0;
    }
    usize::from(grapheme.cell_width())
}

/// Return the terminal display width of a string slice.
pub(crate) fn str_display_width(s: &str) -> usize {
    s.graphemes(true).map(grapheme_width).sum()
}

fn is_whitespace(grapheme: &str) -> bool {
    grapheme.chars().all(char::is_whitespace)
}

pub(super) fn wrap_code_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let mut out = Vec::new();
    let mut current = Vec::new();
    let mut current_width = 0usize;

    for span in spans {
        let style = span.style;
        for grapheme in span.content.graphemes(true) {
            if grapheme.contains('\n') {
                out.push(cells_to_spans(std::mem::take(&mut current)));
                current_width = 0;
                continue;
            }

            let grapheme_width = grapheme_width(grapheme);
            if grapheme_width > 0
                && !current.is_empty()
                && current_width.saturating_add(grapheme_width) > width
            {
                out.push(cells_to_spans(std::mem::take(&mut current)));
                current_width = 0;
            }
            current.push((grapheme.to_string(), style));
            current_width = current_width.saturating_add(grapheme_width);
        }
    }

    if !current.is_empty() || out.is_empty() {
        out.push(cells_to_spans(current));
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
                .graphemes(true)
                .map(|grapheme| (grapheme.to_string(), style))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    if cells.is_empty() {
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut current: Vec<Cell> = Vec::new();
    let mut current_width = 0usize;
    let mut last_space: Option<usize> = None;

    for (grapheme, style) in cells {
        if grapheme.contains('\n') {
            lines.push(cells_to_line(std::mem::take(&mut current)));
            current_width = 0;
            last_space = None;
            continue;
        }

        current_width += grapheme_width(&grapheme);
        if is_whitespace(&grapheme) {
            last_space = Some(current.len());
        }
        current.push((grapheme, style));

        if current_width > width {
            let split_at = last_space.unwrap_or_else(|| current.len().saturating_sub(1));
            let rest = current.split_off(split_at + usize::from(last_space.is_some()));
            let mut line_cells = std::mem::take(&mut current);
            trim_trailing_ws(&mut line_cells);
            lines.push(cells_to_line(line_cells));
            current = rest;
            trim_leading_ws(&mut current);
            current_width = current
                .iter()
                .map(|(grapheme, _)| grapheme_width(grapheme))
                .sum();
            last_space = current
                .iter()
                .enumerate()
                .rev()
                .find(|(_, (grapheme, _))| is_whitespace(grapheme))
                .map(|(idx, _)| idx);
        }
    }

    if !current.is_empty() {
        trim_trailing_ws(&mut current);
        lines.push(cells_to_line(current));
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
    for grapheme in line.graphemes(true) {
        let grapheme_width = grapheme_width(grapheme);
        if grapheme_width > 0
            && !current.is_empty()
            && current_width.saturating_add(grapheme_width) > width
        {
            out.push(std::mem::take(&mut current));
            current_width = 0;
        }
        current.push_str(grapheme);
        current_width = current_width.saturating_add(grapheme_width);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn cells_to_line(cells: Vec<Cell>) -> Line<'static> {
    Line::from(cells_to_spans(cells))
}

fn cells_to_spans(cells: Vec<Cell>) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (grapheme, style) in cells {
        if let Some(last) = spans.last_mut()
            && last.style == style
        {
            last.content.to_mut().push_str(&grapheme);
            continue;
        }
        spans.push(Span::styled(grapheme, style));
    }
    spans
}

fn trim_leading_ws(cells: &mut Vec<Cell>) {
    let first_non_ws = cells
        .iter()
        .position(|(grapheme, _)| !is_whitespace(grapheme))
        .unwrap_or(cells.len());
    cells.drain(0..first_non_ws);
}

fn trim_trailing_ws(cells: &mut Vec<Cell>) {
    while cells
        .last()
        .is_some_and(|(grapheme, _)| is_whitespace(grapheme))
    {
        cells.pop();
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
    spans_text_width(spans)
}

/// Display width of spans as ratatui draws them (newlines occupy no cells).
pub(crate) fn spans_text_width(spans: &[Span<'static>]) -> usize {
    spans
        .iter()
        .map(|span| str_display_width(&span.content))
        .sum()
}

pub(crate) fn truncate_spans_to_width(
    spans: Vec<Span<'static>>,
    max_width: usize,
) -> Vec<Span<'static>> {
    if max_width == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut used = 0usize;
    for span in spans {
        if used >= max_width {
            break;
        }
        let span_width = str_display_width(&span.content);
        let remaining = max_width.saturating_sub(used);
        if span_width <= remaining {
            out.push(span);
            used += span_width;
        } else {
            let mut truncated = String::new();
            let mut truncated_width = 0usize;
            for grapheme in span.content.graphemes(true) {
                let w = grapheme_width(grapheme);
                if truncated_width + w > remaining {
                    break;
                }
                truncated.push_str(grapheme);
                truncated_width += w;
            }
            if !truncated.is_empty() {
                out.push(Span::styled(truncated, span.style));
            }
            break;
        }
    }
    out
}

pub(super) fn trim_blank_edges(lines: &mut Vec<Line<'static>>) {
    while lines.first().is_some_and(|line| line.width() == 0) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.width() == 0) {
        lines.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn spans_text(spans: &[Span<'static>]) -> String {
        spans.iter().map(|span| span.content.as_ref()).collect()
    }

    #[test]
    fn grapheme_width_matches_cells_ratatui_draws() {
        for (grapheme, cells) in [
            ("a", 1),
            ("界", 2),
            ("🚀", 2),
            ("👍🏽", 2),
            ("👨‍👩‍👧", 2),
            ("🇯🇵", 2),
            ("\n", 0),
            ("\r\n", 0),
        ] {
            assert_eq!(grapheme_width(grapheme), cells, "{grapheme:?}");
        }
        assert_eq!(str_display_width("a👍🏽b"), 4);
    }

    #[test]
    fn code_wrapping_never_splits_a_grapheme_cluster() {
        let family = "👨‍👩‍👧";
        let input = family.repeat(3);

        for lines in [
            wrap_code_line(&input, 3),
            wrap_code_spans(vec![Span::raw(input.clone())], 3)
                .iter()
                .map(|line| spans_text(line))
                .collect(),
        ] {
            assert_eq!(lines, vec![family; 3]);
        }
        // A cluster wider than the remaining room is dropped whole, never halved.
        let truncated = truncate_spans_to_width(vec![Span::raw(format!("ab{family}"))], 3);
        assert_eq!(spans_text(&truncated), "ab");
    }

    #[test]
    fn code_span_wrapping_preserves_wide_characters_without_overflow() {
        let input = "abc界def語ghi";
        let style = Style::default().fg(Color::Cyan);
        let lines = wrap_code_spans(vec![Span::styled(input, style)], 5);

        assert!(lines.iter().all(|line| spans_text_width(line) <= 5));
        assert_eq!(
            lines
                .iter()
                .flat_map(|line| line.iter())
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            input
        );
        assert!(lines.iter().flatten().all(|span| span.style == style));
    }

    #[test]
    fn plain_code_wrapping_preserves_wide_characters_without_overflow() {
        let input = "abc界def語ghi";
        let lines = wrap_code_line(input, 5);

        assert!(lines.iter().all(|line| str_display_width(line) <= 5));
        assert_eq!(lines.concat(), input);
    }

    #[test]
    fn span_truncation_respects_display_width_and_styles() {
        let red = Style::default().fg(Color::Red);
        let blue = Style::default().fg(Color::Blue);
        let spans = vec![
            Span::styled("ab", red),
            Span::styled("界cd", blue),
            Span::styled("ignored", red),
        ];

        let truncated = truncate_spans_to_width(spans, 5);

        assert_eq!(spans_text_width(&truncated), 5);
        assert_eq!(spans_text(&truncated), "ab界c");
        assert_eq!(truncated[0].style, red);
        assert_eq!(truncated[1].style, blue);
    }
}
