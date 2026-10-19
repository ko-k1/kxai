//! A terminal stand-in for tests: it replays the backend's output and shows
//! what a terminal with a given width rule would display.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;

use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::buffer::{Buffer, CellWidth};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

use super::width_guard::WidthGuardBackend;

/// How a terminal sizes a grapheme cluster.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TerminalWidths {
    /// tmux, foot, alacritty, WezTerm's default: per code point, so `▶️`
    /// takes one cell.
    PerCodePoint,
    /// kitty, ghostty: per cluster, as ratatui sizes it, so `▶️` takes two.
    PerCluster,
}

impl TerminalWidths {
    pub(crate) fn width(self, grapheme: &str) -> usize {
        match self {
            Self::PerCodePoint => grapheme.chars().map(|c| c.width().unwrap_or(0)).sum(),
            Self::PerCluster => usize::from(grapheme.cell_width()),
        }
    }
}

/// Terminal output a backend writes and a test reads back.
#[derive(Clone, Default)]
pub(crate) struct SharedOutput(Rc<RefCell<Vec<u8>>>);

impl io::Write for SharedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The right half of a wide glyph; the left half holds the glyph.
const CONTINUATION: &str = "\0";

/// Cursor moves, printed graphemes, and a wide glyph erased when either half
/// is overwritten (as kitty does). Colors and other sequences are ignored.
pub(crate) struct TerminalModel {
    widths: TerminalWidths,
    rows: Vec<Vec<String>>,
    cursor: (usize, usize),
}

impl TerminalModel {
    pub(crate) fn new(widths: TerminalWidths, width: u16, height: u16) -> Self {
        Self {
            widths,
            rows: vec![vec![" ".to_string(); usize::from(width)]; usize::from(height)],
            cursor: (0, 0),
        }
    }

    fn erase(&mut self, row: usize, x: usize) {
        let Some(cells) = self.rows.get_mut(row) else {
            return;
        };
        if x > 0 && cells.get(x).is_some_and(|cell| cell == CONTINUATION) {
            cells[x - 1] = " ".to_string();
        }
        if cells.get(x + 1).is_some_and(|cell| cell == CONTINUATION) {
            cells[x + 1] = " ".to_string();
        }
        if let Some(cell) = cells.get_mut(x) {
            *cell = " ".to_string();
        }
    }

    fn print(&mut self, grapheme: &str) {
        let width = self.widths.width(grapheme);
        let (row, x) = self.cursor;
        for offset in 0..width {
            self.erase(row, x + offset);
        }
        if let Some(cells) = self.rows.get_mut(row) {
            if let Some(cell) = cells.get_mut(x) {
                *cell = grapheme.to_string();
            }
            for offset in 1..width {
                if let Some(cell) = cells.get_mut(x + offset) {
                    *cell = CONTINUATION.to_string();
                }
            }
        }
        self.cursor.1 += width;
    }

    pub(crate) fn process(&mut self, output: &[u8]) {
        let output = std::str::from_utf8(output).expect("UTF-8 terminal output");
        let mut rest = output;
        while !rest.is_empty() {
            if let Some(csi) = rest.strip_prefix("\x1b[") {
                let end = csi
                    .find(|c: char| c.is_ascii_alphabetic())
                    .expect("terminated CSI");
                if csi.as_bytes()[end] == b'H' {
                    let mut position = csi[..end].split(';');
                    let row = position.next().unwrap_or("1").parse::<usize>().unwrap();
                    let column = position.next().unwrap_or("1").parse::<usize>().unwrap();
                    self.cursor = (row - 1, column - 1);
                }
                rest = &csi[end + 1..];
                continue;
            }
            let text_end = rest.find('\x1b').unwrap_or(rest.len());
            for grapheme in rest[..text_end].graphemes(true) {
                self.print(grapheme);
            }
            rest = &rest[text_end..];
        }
    }

    /// Each row as shown: a wide glyph once, without its right half.
    pub(crate) fn rows(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|cells| {
                cells
                    .iter()
                    .filter(|cell| *cell != CONTINUATION)
                    .map(String::as_str)
                    .collect()
            })
            .collect()
    }

    /// What this terminal should show for `buffer`: every grapheme, then
    /// blanks for the cells ratatui reserved beyond the terminal's width.
    pub(crate) fn expected_rows(&self, buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                let mut row = String::new();
                let mut x = 0;
                while x < buffer.area.width {
                    let symbol = buffer[(x, y)].symbol();
                    let reserved = usize::from(symbol.cell_width().max(1));
                    row.push_str(symbol);
                    let drawn = self.widths.width(symbol).min(reserved);
                    row.push_str(&" ".repeat(reserved - drawn.max(1).min(reserved)));
                    x += reserved as u16;
                }
                row
            })
            .collect()
    }
}

/// A guarded crossterm backend wired to a terminal model: each frame is sent
/// as a diff against the last, as `Terminal::draw` does.
pub(crate) struct Replay {
    backend: WidthGuardBackend<CrosstermBackend<SharedOutput>>,
    output: SharedOutput,
    consumed: usize,
    previous: Buffer,
    terminal: TerminalModel,
}

impl Replay {
    pub(crate) fn new(area: ratatui::layout::Rect, widths: TerminalWidths) -> Self {
        let output = SharedOutput::default();
        Self {
            backend: WidthGuardBackend::new(CrosstermBackend::new(output.clone())),
            output,
            consumed: 0,
            previous: Buffer::empty(area),
            terminal: TerminalModel::new(widths, area.width, area.height),
        }
    }

    pub(crate) fn draw(&mut self, frame: &Buffer) -> &TerminalModel {
        self.backend
            .draw(self.previous.diff(frame).into_iter())
            .expect("draw to memory");
        self.previous = frame.clone();
        let output = self.output.0.borrow();
        self.terminal.process(&output[self.consumed..]);
        self.consumed = output.len();
        &self.terminal
    }
}

/// Replay `frames` and return the terminal after the last.
pub(crate) fn replay_frames(frames: &[Buffer], widths: TerminalWidths) -> TerminalModel {
    let mut replay = Replay::new(frames[0].area, widths);
    for frame in frames {
        replay.draw(frame);
    }
    replay.terminal
}
