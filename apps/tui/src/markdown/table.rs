use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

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

pub(super) fn fit_table_width(widths: &mut [usize], max_width: usize) {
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
