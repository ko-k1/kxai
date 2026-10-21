//! Rendered lines that know which projection text each content column shows.

use std::borrow::Cow;
use std::ops::Range;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// One drawn grapheme.
#[derive(Clone, Debug)]
pub(crate) struct Cell {
    pub(crate) symbol: Cow<'static, str>,
    pub(crate) style: Style,
    pub(crate) width: usize,
    /// Projection bytes the cell shows; `None` for chrome.
    pub(crate) text: Option<Range<usize>>,
    /// Projection bytes a click on this chrome cell copies (a code block's
    /// `copy` button).
    pub(crate) copies: Option<Range<usize>>,
}

impl Cell {
    /// Style-only cells to the end of the row: no symbol, `width` columns.
    pub(crate) fn fill(width: usize, style: Style) -> Self {
        Self {
            symbol: Cow::Borrowed(""),
            style,
            width,
            text: None,
            copies: None,
        }
    }

    pub(crate) fn is_fill(&self) -> bool {
        self.symbol.is_empty() && self.width > 0
    }

    pub(crate) fn chrome(symbol: impl Into<String>, style: Style) -> Self {
        let symbol: String = symbol.into();
        let width = crate::markdown::str_display_width(&symbol);
        Self {
            symbol: Cow::Owned(symbol),
            style,
            width,
            text: None,
            copies: None,
        }
    }

    /// A chrome label that copies projection bytes `copies` when clicked.
    pub(crate) fn button(symbol: &str, style: Style, copies: Range<usize>) -> Self {
        Self {
            copies: Some(copies),
            ..Self::chrome(symbol, style)
        }
    }
}

/// Every ASCII byte in order, so a one-byte grapheme borrows its symbol.
static ASCII: [u8; 128] = {
    let mut bytes = [0u8; 128];
    let mut byte = 0;
    while byte < 128 {
        bytes[byte] = byte as u8;
        byte += 1;
    }
    bytes
};

/// A cell symbol: borrowed for ASCII, the bulk of most text, owned otherwise.
///
/// WHY: layout makes a cell per grapheme; allocating each one was the bulk
/// of a re-layout's cost.
fn shared_symbol(grapheme: &str) -> Cow<'static, str> {
    match grapheme.as_bytes() {
        [byte] if byte.is_ascii() => {
            let at = usize::from(*byte);
            Cow::Borrowed(std::str::from_utf8(&ASCII[at..=at]).expect("ASCII is UTF-8"))
        }
        _ => Cow::Owned(grapheme.to_string()),
    }
}

/// Push the cells that draw one source grapheme, all pointing at `text`.
pub(crate) fn push_grapheme(
    cells: &mut Vec<Cell>,
    grapheme: &str,
    style: Style,
    text: Range<usize>,
    profile: super::TerminalWidthProfile,
) {
    use unicode_segmentation::UnicodeSegmentation;

    use crate::markdown::grapheme_width;

    match profile.display(grapheme) {
        // WHY: the common case draws the grapheme as is; one allocation.
        Cow::Borrowed(symbol) => cells.push(Cell {
            symbol: shared_symbol(symbol),
            style,
            width: grapheme_width(symbol),
            text: Some(text),
            copies: None,
        }),
        Cow::Owned(shown) => {
            for symbol in shown.graphemes(true) {
                cells.push(Cell {
                    symbol: shared_symbol(symbol),
                    style,
                    width: grapheme_width(symbol),
                    text: Some(text.clone()),
                    copies: None,
                });
            }
        }
    }
}

/// Content columns of a line and the projection bytes they show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub columns: Range<u16>,
    pub text: Range<usize>,
}

/// A clickable label on a line: its columns and the projection bytes a
/// click copies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyButton {
    pub columns: Range<u16>,
    pub text: Range<usize>,
}

/// What a view keeps beside a drawn line: its text map, style-only fill, and
/// copy button.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineMeta {
    pub segments: Vec<Segment>,
    pub fill: Option<(Style, Range<u16>)>,
    pub copy: Option<CopyButton>,
}

/// A drawable line plus the map from its content columns to projection text.
///
/// INVARIANT: chrome (padding, bars, markers, borders) lies outside every
/// segment, and a segment's columns show its projection slice grapheme for
/// grapheme (after the width profile's display normalization).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RenderedLine {
    pub line: Line<'static>,
    pub segments: Vec<Segment>,
    /// Columns after the spans painted with a style only, such as a
    /// Surface's background out to the row's end.
    ///
    /// WHY: filling them with space characters made every frame draw a
    /// grapheme per cell; styling a range costs a fraction of that.
    pub fill: Option<(Style, Range<u16>)>,
    pub copy: Option<CopyButton>,
}

impl RenderedLine {
    pub(crate) fn from_cells(cells: &[Cell]) -> Self {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut segments: Vec<Segment> = Vec::new();
        // The text range of the previous cell, while it continues a segment.
        let mut previous: Option<Range<usize>> = None;
        let mut column = 0u16;
        let mut fill = None;
        let mut copy: Option<CopyButton> = None;
        for cell in cells {
            if cell.is_fill() {
                let end = column.saturating_add(cell.width as u16);
                fill = Some((cell.style, column..end));
                column = end;
                continue;
            }
            match spans.last_mut() {
                Some(last) if last.style == cell.style => {
                    last.content.to_mut().push_str(&cell.symbol);
                }
                _ => spans.push(Span::styled(cell.symbol.to_string(), cell.style)),
            }
            let end = column.saturating_add(cell.width as u16);
            if let Some(copies) = &cell.copies {
                match &mut copy {
                    Some(button) if button.columns.end == column => button.columns.end = end,
                    _ => {
                        copy = Some(CopyButton {
                            columns: column..end,
                            text: copies.clone(),
                        });
                    }
                }
            }
            match &cell.text {
                Some(text) => {
                    // A source grapheme drawn as several cells repeats its range.
                    let continues = previous
                        .as_ref()
                        .is_some_and(|prev| prev.end == text.start || prev == text);
                    match segments.last_mut() {
                        Some(segment) if continues => {
                            segment.columns.end = end;
                            segment.text.end = segment.text.end.max(text.end);
                        }
                        _ => segments.push(Segment {
                            columns: column..end,
                            text: text.clone(),
                        }),
                    }
                    previous = Some(text.clone());
                }
                None => previous = None,
            }
            column = end;
        }
        Self {
            line: Line::from(spans),
            segments,
            fill,
            copy,
        }
    }

    pub fn width(&self) -> usize {
        self.line.width()
    }

    /// A line of chrome only: nothing in it is selectable text.
    pub fn chrome(line: Line<'static>) -> Self {
        Self {
            line,
            ..Self::default()
        }
    }

    /// The drawable line and what the view keeps beside it.
    pub fn split(self) -> (Line<'static>, LineMeta) {
        (
            self.line,
            LineMeta {
                segments: self.segments,
                fill: self.fill,
                copy: self.copy,
            },
        )
    }

    /// The line behind a chrome prefix, its segments moved right to match.
    pub(crate) fn prefixed(mut self, prefix: Span<'static>) -> Self {
        let shift = crate::markdown::str_display_width(&prefix.content) as u16;
        self.line.spans.insert(0, prefix);
        for segment in &mut self.segments {
            segment.columns = segment.columns.start + shift..segment.columns.end + shift;
        }
        if let Some((_, columns)) = &mut self.fill {
            *columns = columns.start + shift..columns.end + shift;
        }
        if let Some(button) = &mut self.copy {
            button.columns = button.columns.start + shift..button.columns.end + shift;
        }
        self
    }

    /// The line with its segments pointing `bytes` further into the projection.
    pub(crate) fn offset_text(mut self, bytes: usize) -> Self {
        for segment in &mut self.segments {
            segment.text = segment.text.start + bytes..segment.text.end + bytes;
        }
        if let Some(button) = &mut self.copy {
            button.text = button.text.start + bytes..button.text.end + bytes;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(symbol: &str, text: Range<usize>) -> Cell {
        Cell {
            symbol: Cow::Owned(symbol.to_string()),
            style: Style::default(),
            width: crate::markdown::str_display_width(symbol),
            text: Some(text),
            copies: None,
        }
    }

    #[test]
    fn contiguous_content_forms_one_segment_and_chrome_splits_it() {
        let cells = [
            Cell::chrome("│ ", Style::default()),
            content("a", 0..1),
            content("漢", 1..4),
            Cell::chrome(" │ ", Style::default()),
            content("b", 5..6),
        ];
        let line = RenderedLine::from_cells(&cells);
        assert_eq!(
            line.segments,
            vec![
                Segment {
                    columns: 2..5,
                    text: 0..4
                },
                Segment {
                    columns: 8..9,
                    text: 5..6
                },
            ]
        );
        assert_eq!(line.width(), 9);
    }

    #[test]
    fn a_gap_in_the_text_starts_a_new_segment() {
        let line = RenderedLine::from_cells(&[content("a", 0..1), content("b", 2..3)]);
        assert_eq!(line.segments.len(), 2);
    }

    #[test]
    fn prefix_and_offset_move_segments() {
        let line = RenderedLine::from_cells(&[content("a", 0..1)])
            .prefixed(Span::raw("│  "))
            .offset_text(10);
        assert_eq!(
            line.segments,
            vec![Segment {
                columns: 3..4,
                text: 10..11
            }]
        );
    }
}
