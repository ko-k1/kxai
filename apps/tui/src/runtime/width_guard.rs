//! Terminal output that survives grapheme-width disagreements.

use std::iter;
use std::ops::Range;

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Cell, CellWidth};
use ratatui::layout::{Position, Size};

/// A backend that draws each multi-code-point grapheme so a terminal that
/// sizes it differently from ratatui cannot corrupt the row.
///
/// WHY: ratatui sizes `▶️` (U+25B6 U+FE0F), keycaps, ZWJ sequences, and flags
/// with Unicode widths, and terminals disagree with it and with each other:
/// kitty, ghostty, and tmux 3.7 draw `▶️` two cells wide, while older tmux,
/// screen, and others draw it one cell wide. The TUI measures the terminal at
/// startup (`render::TerminalWidthProfile`); this guard covers the graphemes
/// the measurement does not, and terminals that answer it wrongly. A narrower terminal
/// never paints the skipped cell, so it keeps the previous frame's glyph; a
/// wider one shifts the rest of the row (ratatui's diff also prints the
/// trailing cell of a VS16 grapheme where the cursor happens to be). Such a
/// grapheme is drawn in its own run: its trailing cells are blanked first,
/// then the grapheme overwrites as many as the terminal gives it; trailing
/// cells the diff sends after it are dropped, and the next cell opens a new
/// run, so the inner backend moves the cursor there explicitly instead of
/// trusting the terminal's advance. Single code points (ASCII, CJK, most emoji), on which
/// terminals agree, keep the one-run path.
pub(crate) struct WidthGuardBackend<B> {
    inner: B,
}

impl<B> WidthGuardBackend<B> {
    pub(crate) fn new(inner: B) -> Self {
        Self { inner }
    }

    #[cfg(test)]
    pub(crate) fn inner(&self) -> &B {
        &self.inner
    }
}

/// Whether terminals may disagree on how many cells `symbol` takes.
fn has_disputed_width(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    chars.next().is_some() && chars.next().is_some()
}

impl<B: Backend> Backend for WidthGuardBackend<B> {
    type Error = B::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut run: Vec<(u16, u16, &'a Cell)> = Vec::new();
        // Cells hidden under the last disputed grapheme: its row and columns.
        let mut covered: Option<(u16, Range<u16>)> = None;
        for (x, y, cell) in content {
            // WHY: for a VS16 grapheme ratatui's diff also sends the trailing
            // cell, right after the grapheme and without a cursor move. Printed,
            // it lands past a two-cell glyph and shifts the row, or, after an
            // explicit move, overwrites the glyph's right half, which kitty
            // answers by erasing the glyph. It was blanked before the grapheme.
            if covered
                .as_ref()
                .is_some_and(|(row, columns)| *row == y && columns.contains(&x))
            {
                continue;
            }
            covered = None;
            if !has_disputed_width(cell.symbol()) {
                run.push((x, y, cell));
                continue;
            }
            if !run.is_empty() {
                self.inner.draw(run.drain(..))?;
            }
            // The blank keeps the grapheme's style so a code pane or striped
            // row stays one surface where a narrow terminal leaves it showing.
            let mut blank = Cell::EMPTY;
            blank.set_style(cell.style());
            let end = x.saturating_add(cell.cell_width());
            covered = Some((y, x.saturating_add(1)..end));
            let trailing = (1..cell.cell_width()).map(|offset| (x.saturating_add(offset), y));
            self.inner.draw(
                trailing
                    .map(|(tx, ty)| (tx, ty, &blank))
                    .chain(iter::once((x, y, cell))),
            )?;
        }
        if run.is_empty() {
            return Ok(());
        }
        self.inner.draw(run.into_iter())
    }

    fn append_lines(&mut self, n: u16) -> Result<(), Self::Error> {
        self.inner.append_lines(n)
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> Result<Size, Self::Error> {
        self.inner.size()
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use ratatui::backend::CrosstermBackend;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Style};
    use ratatui::text::{Line, Span};

    use super::*;
    use crate::runtime::terminal_model::{TerminalWidths, replay_frames};

    /// Records every `draw` call as the runs the backend received.
    #[derive(Default)]
    struct RunRecorder {
        runs: Vec<Vec<(u16, u16, String)>>,
    }

    impl Backend for RunRecorder {
        type Error = Infallible;

        fn draw<'a, I>(&mut self, content: I) -> Result<(), Infallible>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            self.runs.push(
                content
                    .map(|(x, y, cell)| (x, y, cell.symbol().to_string()))
                    .collect(),
            );
            Ok(())
        }

        fn hide_cursor(&mut self) -> Result<(), Infallible> {
            Ok(())
        }

        fn show_cursor(&mut self) -> Result<(), Infallible> {
            Ok(())
        }

        fn get_cursor_position(&mut self) -> Result<Position, Infallible> {
            Ok(Position::ORIGIN)
        }

        fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> Result<(), Infallible> {
            Ok(())
        }

        fn clear(&mut self) -> Result<(), Infallible> {
            Ok(())
        }

        fn clear_region(&mut self, _: ClearType) -> Result<(), Infallible> {
            Ok(())
        }

        fn size(&self) -> Result<Size, Infallible> {
            Ok(Size::new(80, 24))
        }

        fn window_size(&mut self) -> Result<WindowSize, Infallible> {
            Ok(WindowSize {
                columns_rows: Size::new(80, 24),
                pixels: Size::default(),
            })
        }

        fn flush(&mut self) -> Result<(), Infallible> {
            Ok(())
        }
    }

    fn buffer_of(text: &str, width: u16) -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, 1));
        buffer.set_line(
            0,
            0,
            &Line::from(Span::styled(text, Style::default().bg(Color::Blue))),
            width,
        );
        buffer
    }

    fn draw_diff<B: Backend>(backend: &mut B, previous: &Buffer, next: &Buffer) {
        backend
            .draw(previous.diff(next).into_iter())
            .unwrap_or_else(|_| panic!("draw failed"));
    }

    fn symbols(run: &[(u16, u16, String)]) -> Vec<(u16, &str)> {
        run.iter().map(|(x, _, s)| (*x, s.as_str())).collect()
    }

    #[test]
    fn disputed_graphemes_draw_alone_after_blanking_their_trailing_cells() {
        let mut backend = WidthGuardBackend::new(RunRecorder::default());
        let previous = Buffer::empty(Rect::new(0, 0, 8, 1));

        draw_diff(&mut backend, &previous, &buffer_of("a▶️b1️⃣c", 8));

        let runs = &backend.inner().runs;
        assert_eq!(runs.len(), 5, "{runs:?}");
        assert_eq!(symbols(&runs[0]), [(0, "a")]);
        assert_eq!(symbols(&runs[1]), [(2, " "), (1, "▶️")]);
        assert_eq!(symbols(&runs[2]), [(3, "b")]);
        assert_eq!(symbols(&runs[3]), [(5, " "), (4, "1️⃣")]);
        assert_eq!(symbols(&runs[4]), [(6, "c")]);
    }

    /// Each frame puts a VS16 grapheme where the last one had other text, as
    /// scrolling does, so ratatui's diff also emits the grapheme's trailing
    /// cell.
    const SCROLLED_FRAMES: [&str; 4] = ["abcdefghij", "a▶️cdefghi", "xyz", "q▶️rs1️⃣t"];

    fn assert_scrolled_rows_hold(widths: TerminalWidths) {
        let frames: Vec<Buffer> = SCROLLED_FRAMES
            .iter()
            .map(|frame| buffer_of(frame, 12))
            .collect();
        for end in 1..=frames.len() {
            let terminal = replay_frames(&frames[..end], widths);
            assert_eq!(
                terminal.rows(),
                terminal.expected_rows(&frames[end - 1]),
                "{widths:?} after frame {}",
                end - 1
            );
        }
    }

    #[test]
    fn scrolling_vs16_graphemes_keeps_rows_on_a_per_cluster_terminal() {
        assert_scrolled_rows_hold(TerminalWidths::PerCluster);
    }

    #[test]
    fn scrolling_vs16_graphemes_keeps_rows_on_a_per_code_point_terminal() {
        assert_scrolled_rows_hold(TerminalWidths::PerCodePoint);
    }

    #[test]
    fn single_code_point_rows_stay_one_run() {
        let mut backend = WidthGuardBackend::new(RunRecorder::default());
        let previous = Buffer::empty(Rect::new(0, 0, 10, 1));

        draw_diff(&mut backend, &previous, &buffer_of("a界🚀→b", 10));

        assert_eq!(backend.inner().runs.len(), 1);
    }

    #[test]
    fn the_terminal_gets_a_blank_then_explicit_cursor_moves_around_a_disputed_grapheme() {
        let blank = Buffer::empty(Rect::new(0, 0, 6, 1));
        let mut output = Vec::new();
        let mut backend = WidthGuardBackend::new(CrosstermBackend::new(&mut output));
        draw_diff(&mut backend, &blank, &buffer_of("a▶️b", 6));
        let output = String::from_utf8(output).unwrap();

        // Columns are 1-based: blank column 3, then the grapheme at 2, then a
        // cursor move to 4 instead of trusting the terminal's advance.
        let at = |needle: &str| {
            output
                .find(needle)
                .unwrap_or_else(|| panic!("{needle:?} missing from {output:?}"))
        };
        assert!(at("\x1b[1;3H") < at("\x1b[1;2H"), "{output:?}");
        assert!(at("\x1b[1;2H") < at("▶️"), "{output:?}");
        assert!(at("▶️") < at("\x1b[1;4H"), "{output:?}");
        assert!(at("\x1b[1;4H") < at("b"), "{output:?}");
    }
}
