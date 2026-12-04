//! One-cell line separators between chat panes and around the terminal pane
//! and sidebar, drawn instead of a full frame around each region.
//!
//! WHY: a frame costs every region two columns and two rows of content; a
//! shared line costs one cell and still shows where each region ends.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
};

use crate::theme::theme;

/// How a separator is drawn.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct SeparatorLook {
    /// The region it bounds has focus.
    pub(super) active: bool,
    /// The pointer is over it or holds it.
    pub(super) highlighted: bool,
}

impl SeparatorLook {
    fn style(self) -> Style {
        let colors = theme();
        if self.highlighted {
            Style::default()
                .fg(colors.accent)
                .add_modifier(Modifier::BOLD)
        } else if self.active {
            Style::default().fg(colors.accent)
        } else {
            Style::default().fg(colors.border)
        }
    }
}

/// Draw a vertical (`width == 1`) or horizontal line filling `area`.
pub(super) fn render_line(f: &mut Frame, area: Rect, look: SeparatorLook) {
    let symbol = if area.width == 1 && area.height > 1 {
        "│"
    } else {
        "─"
    };
    let style = look.style();
    let buffer = f.buffer_mut();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol(symbol).set_style(style);
            }
        }
    }
}

/// Lines between split chat panes, joined where they cross.
pub(super) fn render_pane_separators(f: &mut Frame, separators: &[Rect]) {
    for area in separators {
        render_line(f, *area, SeparatorLook::default());
    }
    // WHY: a balanced split puts each half's vertical line against the
    // shared horizontal one; a tee there reads as one grid, not two lines
    // that happen to touch.
    let verticals: Vec<Rect> = separators
        .iter()
        .copied()
        .filter(|area| area.width == 1 && area.height > 1)
        .collect();
    for horizontal in separators.iter().filter(|area| area.height == 1) {
        for x in horizontal.left()..horizontal.right() {
            let above = verticals
                .iter()
                .any(|v| v.x == x && v.bottom() == horizontal.y);
            let below = verticals
                .iter()
                .any(|v| v.x == x && v.y == horizontal.bottom());
            let symbol = match (above, below) {
                (true, true) => "┼",
                (true, false) => "┴",
                (false, true) => "┬",
                (false, false) => continue,
            };
            if let Some(cell) = f.buffer_mut().cell_mut((x, horizontal.y)) {
                cell.set_symbol(symbol);
            }
        }
    }
}

/// The row above the terminal pane: a line carrying the pane's `label` on
/// the left and a key `hint` on the right when there is room.
pub(super) fn render_labelled_line(
    f: &mut Frame,
    area: Rect,
    label: &str,
    hint: &str,
    look: SeparatorLook,
) {
    render_line(f, area, look);
    if area.height == 0 || area.width < 4 {
        return;
    }
    let text_style = if look.active || look.highlighted {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme().muted)
    };
    let label = format!(" {label} ");
    let label_width = crate::markdown::str_display_width(&label) as u16;
    let room = area.width.saturating_sub(2);
    let label = crate::markdown::ellipsize(&label, room as usize);
    f.buffer_mut()
        .set_string(area.x + 1, area.y, &label, text_style);

    let hint = format!(" {hint} ");
    let hint_width = crate::markdown::str_display_width(&hint) as u16;
    if !hint.trim().is_empty() && label_width + hint_width + 4 <= area.width {
        let x = area.right() - hint_width - 1;
        f.buffer_mut()
            .set_string(x, area.y, &hint, Style::default().fg(theme().muted));
    }
}

/// Where the terminal row meets the sidebar column.
pub(super) fn render_junction(f: &mut Frame, x: u16, y: u16, look: SeparatorLook) {
    if let Some(cell) = f.buffer_mut().cell_mut((x, y)) {
        cell.set_symbol("┤").set_style(look.style());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn row(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect()
    }

    #[test]
    fn pane_separators_draw_lines_and_join_where_they_meet() {
        let mut terminal = Terminal::new(TestBackend::new(9, 5)).unwrap();
        let frame = terminal
            .draw(|f| {
                render_pane_separators(
                    f,
                    &[
                        Rect::new(0, 2, 9, 1),
                        Rect::new(4, 0, 1, 2),
                        Rect::new(4, 3, 1, 2),
                    ],
                );
            })
            .unwrap();
        let buffer = frame.buffer;
        assert_eq!(row(buffer, 0), "    │    ");
        assert_eq!(row(buffer, 2), "────┼────");
        assert_eq!(buffer[(4, 3)].symbol(), "│");

        let frame = terminal
            .draw(|f| {
                render_pane_separators(f, &[Rect::new(0, 2, 9, 1), Rect::new(4, 0, 1, 2)]);
            })
            .unwrap();
        assert_eq!(row(frame.buffer, 2), "────┴────");
    }

    #[test]
    fn labelled_line_names_the_pane_and_drops_the_hint_when_narrow() {
        let mut terminal = Terminal::new(TestBackend::new(40, 1)).unwrap();
        let frame = terminal
            .draw(|f| {
                render_labelled_line(
                    f,
                    Rect::new(0, 0, 40, 1),
                    "Terminal",
                    "Ctrl+X hide",
                    SeparatorLook::default(),
                );
            })
            .unwrap();
        assert_eq!(
            row(frame.buffer, 0),
            "─ Terminal ─────────────── Ctrl+X hide ─"
        );

        let mut narrow = Terminal::new(TestBackend::new(20, 1)).unwrap();
        let frame = narrow
            .draw(|f| {
                render_labelled_line(
                    f,
                    Rect::new(0, 0, 20, 1),
                    "Terminal",
                    "Ctrl+X hide",
                    SeparatorLook::default(),
                );
            })
            .unwrap();
        assert_eq!(row(frame.buffer, 0), "─ Terminal ─────────");
    }
}
