//! Surfaces: a background with padding instead of border glyphs.

use ratatui::style::{Color, Modifier, Style};

use super::lines::Cell;

/// How a block's rows are framed.
#[derive(Clone, Debug)]
pub(crate) struct Surface {
    pub(crate) bg: Color,
    /// A one-column bar in this color at the left edge.
    pub(crate) accent: Option<Color>,
    /// A dimmed first row, such as a code block's language.
    pub(crate) header: Option<String>,
    pub(crate) header_fg: Color,
}

/// Columns of padding on each side of a Surface's content.
const PADDING: usize = 1;

impl Surface {
    /// Columns left for content inside `width`.
    pub(crate) fn content_width(&self, width: usize) -> usize {
        width
            .saturating_sub(usize::from(self.accent.is_some()) + 2 * PADDING)
            .max(1)
    }

    /// The width that fits `content` columns of content.
    pub(crate) fn width_for(&self, content: usize) -> usize {
        content + usize::from(self.accent.is_some()) + 2 * PADDING
    }

    /// Frame `rows` to exactly `width` columns: accent, padding, content on
    /// the background, fill. Every added cell is chrome.
    pub(crate) fn frame(&self, rows: Vec<Vec<Cell>>, width: usize) -> Vec<Vec<Cell>> {
        let fill = Style::default().bg(self.bg);
        let mut framed = Vec::with_capacity(rows.len() + 1);
        if let Some(header) = &self.header {
            let style = fill.fg(self.header_fg).add_modifier(Modifier::DIM);
            framed.push(self.row(vec![Cell::chrome(header.clone(), style)], width));
        }
        for row in rows {
            let row = row
                .into_iter()
                .map(|mut cell| {
                    if cell.style.bg.is_none() {
                        cell.style = cell.style.bg(self.bg);
                    }
                    cell
                })
                .collect();
            framed.push(self.row(row, width));
        }
        framed
    }

    fn row(&self, content: Vec<Cell>, width: usize) -> Vec<Cell> {
        let fill = Style::default().bg(self.bg);
        let mut row = Vec::with_capacity(content.len() + 4);
        if let Some(accent) = self.accent {
            row.push(Cell::chrome("▌", fill.fg(accent)));
        }
        row.push(Cell::chrome(" ".repeat(PADDING), fill));
        let used: usize = row.iter().map(|cell| cell.width).sum::<usize>()
            + content.iter().map(|cell| cell.width).sum::<usize>();
        row.extend(content);
        if width > used {
            row.push(Cell::fill(width - used, fill));
        }
        row
    }
}
