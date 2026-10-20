use std::borrow::Cow;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

/// Add the delimiter row a streaming table has not received yet.
///
/// WHY: a table's header row arrives before its delimiter row, so until then
/// the parser shows raw pipes (or a setext heading, while the delimiter is a
/// lone `-`) and the block reflows into a table a frame later. Completing the
/// delimiter renders the table from its first row. Only the tail of the text
/// is touched, and never inside a code fence.
pub(super) fn complete_streaming_table_header(text: &str) -> Cow<'_, str> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    // A blank line after the header ends the block: it is not a table.
    if body.trim().is_empty() || body.ends_with('\n') {
        return Cow::Borrowed(text);
    }
    // WHY: this runs on every streaming frame; read only the last three
    // lines, newest first, and scan the rest for fences only on a match.
    let mut tail = body.rsplitn(4, '\n');
    let last = tail.next().unwrap_or_default();
    let previous = tail.next();
    let before_previous = tail.next();
    let is_row = |line: Option<&str>| line.is_some_and(is_pipe_row);

    let (header, kept) = if is_pipe_row(last) && !is_delimiter_prefix(last) && !is_row(previous) {
        (last, body)
    } else if is_delimiter_prefix(last) && is_row(previous) && !is_row(before_previous) {
        // Drop the partial delimiter row; a whole one replaces it.
        (
            previous.unwrap_or_default(),
            &body[..body.len() - last.len() - 1],
        )
    } else {
        return Cow::Borrowed(text);
    };
    let preceding = &kept[..kept.len() - header.len()];
    if inside_code_fence(preceding) {
        return Cow::Borrowed(text);
    }

    let mut completed = String::with_capacity(kept.len() + 64);
    completed.push_str(kept);
    completed.push_str("\n|");
    completed.push_str(&"---|".repeat(table_cell_count(header)));
    Cow::Owned(completed)
}

/// Leading indentation of four columns makes a line an indented code block.
fn block_text(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    (line.len() - trimmed.len() < 4).then_some(trimmed)
}

fn is_pipe_row(line: &str) -> bool {
    block_text(line).is_some_and(|text| text.starts_with('|'))
}

/// A delimiter row as far as it has arrived, such as `|`, `| --`, or `-`.
fn is_delimiter_prefix(line: &str) -> bool {
    block_text(line).is_some_and(|text| {
        !text.is_empty() && text.chars().all(|ch| matches!(ch, '|' | '-' | ':' | ' '))
    })
}

fn inside_code_fence(text: &str) -> bool {
    text.lines()
        .filter_map(block_text)
        .filter(|text| text.starts_with("```") || text.starts_with("~~~"))
        .count()
        % 2
        == 1
}

/// Cells in a pipe row, ignoring escaped `\|` and the outer pipes.
fn table_cell_count(row: &str) -> usize {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = match row.strip_suffix('|') {
        Some(inner) if !inner.ends_with('\\') => inner,
        _ => row,
    };
    let mut escaped = false;
    let mut separators = 0;
    for ch in row.chars() {
        match ch {
            '\\' => escaped = !escaped,
            '|' if !escaped => separators += 1,
            _ => escaped = false,
        }
    }
    separators + 1
}

pub(super) fn table_border(
    left: &str,
    mid: &str,
    right: &str,
    widths: &[usize],
    color: Color,
) -> Line<'static> {
    let mut text = String::from(left);
    for (idx, width) in widths.iter().enumerate() {
        text.push_str(&"─".repeat(*width + 2));
        if idx + 1 < widths.len() {
            text.push_str(mid);
        }
    }
    text.push_str(right);
    Line::from(Span::styled(text, Style::default().fg(color)))
}

pub(crate) fn fit_table_width(widths: &mut [usize], max_width: usize) {
    if widths.is_empty() || max_width == usize::MAX {
        return;
    }

    let border_width = 3 * widths.len() + 1;
    let current = widths.iter().sum::<usize>() + border_width;
    if current <= max_width {
        return;
    }

    let available = max_width.saturating_sub(border_width);
    let min_col = 3usize;
    if available < min_col * widths.len() {
        for width in widths {
            *width = min_col;
        }
        return;
    }

    let total = widths.iter().sum::<usize>().max(1);
    let mut assigned = 0usize;
    for width in widths.iter_mut() {
        *width = ((*width * available) / total).max(min_col);
        assigned += *width;
    }

    while assigned > available {
        if let Some(width) = widths.iter_mut().max() {
            if *width > min_col {
                *width -= 1;
                assigned -= 1;
            } else {
                break;
            }
        }
    }
    while assigned < available {
        if let Some(width) = widths.iter_mut().min() {
            *width += 1;
            assigned += 1;
        }
    }
}
