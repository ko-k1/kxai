//! The gray box `koteli-cli chat` reads a message from on a terminal: a
//! padding row, the `›` row the text is typed on, a padding row, and a dim
//! hint under them, drawn inline under the transcript.
//!
//! WHY raw mode: in the terminal's line mode the echoed text takes whatever
//! colour is set, so a Ctrl+C mid-line would kill the process with the
//! background still gray and turn the shell's prompt gray after it. Read key
//! by key, the box owns Ctrl+C and gives the terminal back as it found it.

use std::io::{self, Write};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// A slash command the box lists and completes while it is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SlashCommand {
    pub(super) name: &'static str,
    /// What follows the name, as the TUI shows it: `<question>`, `[request]`.
    pub(super) args: &'static str,
    pub(super) about: &'static str,
}

impl SlashCommand {
    pub(super) const fn new(name: &'static str, args: &'static str, about: &'static str) -> Self {
        Self { name, args, about }
    }

    /// The name, then what follows it.
    pub(super) fn usage(&self) -> String {
        if self.args.is_empty() {
            self.name.to_owned()
        } else {
            format!("{} {}", self.name, self.args)
        }
    }
}

/// What the user did with the box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ComposerOutcome {
    /// A message to send, or a slash command to run.
    Submit(String),
    /// Ctrl+C or Ctrl+D in an empty box.
    Exit,
}

/// Shown in an empty box.
const PLACEHOLDER: &str = "Ask koteli to do anything";
/// The text row's lead: a space, the prompt, a space.
const PROMPT: &str = " › ";
/// The lead of the rows the text wraps onto, as wide as [`PROMPT`].
const BLANK_LEAD: &str = "   ";
/// Narrower than this, the box drops its lead so the text still fits.
const MIN_LEAD_WIDTH: usize = 8;
/// A pasted tab, as spaces: a tab's own width depends on its column.
const TAB: &str = "    ";
/// Columns assumed when the terminal cannot say.
const FALLBACK_WIDTH: usize = 80;
/// The earlier messages Up and Down step through.
const HISTORY_LIMIT: usize = 500;

// WHY a 256-colour gray with an explicit light text: the box must read on
// dark and light terminal themes alike, and a default foreground is dark on
// a light one. The prompt takes the TUI default theme's accent.
const BOX: &str = "\x1b[0;48;5;236;38;5;252m";
const BOX_FAINT: &str = "\x1b[0;48;5;236;38;5;244m";
const BOX_PROMPT: &str = "\x1b[0;1;48;5;236;38;2;156;115;217m";
const HINT: &str = "\x1b[0;2m";
const RESET: &str = "\x1b[0m";

/// The box, with what this chat sent before for Up and Down.
#[derive(Debug, Default)]
pub(super) struct Composer {
    history: Vec<String>,
    editor: Editor,
    screen: Screen,
    width: usize,
    /// The terminal while the box is open on it.
    terminal: Option<RawTerminal>,
}

impl Composer {
    /// Draw the box under the transcript and read one message from it.
    ///
    /// Blocks until the user sends or leaves, so it runs off the async
    /// runtime. Once sent, the box stays in the transcript as the message.
    pub(super) fn read(&mut self, commands: &[SlashCommand]) -> io::Result<ComposerOutcome> {
        self.open(commands)?;
        loop {
            match event::read().and_then(|event| self.take(event, commands)) {
                Ok(None) => {}
                Ok(Some(outcome)) => return Ok(outcome),
                Err(error) => {
                    // WHY: dropped, the terminal is given back.
                    self.terminal = None;
                    return Err(error);
                }
            }
        }
    }

    /// Draw the box under the transcript, with the draft it was closed with.
    pub(super) fn open(&mut self, commands: &[SlashCommand]) -> io::Result<()> {
        self.terminal = Some(RawTerminal::enter()?);
        self.width = terminal_width();
        self.draw(&mut io::stdout(), commands)
    }

    /// Give the open box what the terminal reported. Sending or leaving
    /// closes it.
    pub(super) fn take(
        &mut self,
        event: Event,
        commands: &[SlashCommand],
    ) -> io::Result<Option<ComposerOutcome>> {
        let outcome = self.step(&mut io::stdout(), event, commands)?;
        if outcome.is_some() {
            self.close()?;
        }
        Ok(outcome)
    }

    /// Take the open box off the screen, keeping what was typed as the draft
    /// of the next one.
    pub(super) fn step_aside(&mut self) -> io::Result<()> {
        if self.terminal.is_some() {
            self.screen.erase(&mut io::stdout())?;
        }
        self.close()
    }

    /// Type `text` at the end of the draft.
    pub(super) fn add_to_draft(&mut self, text: &str) {
        self.editor.cursor = self.editor.text.len();
        self.editor.paste(text);
    }

    fn close(&mut self) -> io::Result<()> {
        self.terminal.take().map_or(Ok(()), RawTerminal::leave)
    }

    fn draw(&mut self, out: &mut impl Write, commands: &[SlashCommand]) -> io::Result<()> {
        let layout = layout(&self.editor, commands, self.width, false);
        self.screen.draw(out, &layout, self.width)
    }

    fn step(
        &mut self,
        out: &mut impl Write,
        event: Event,
        commands: &[SlashCommand],
    ) -> io::Result<Option<ComposerOutcome>> {
        let step = match event {
            Event::Key(key) => self.editor.key(key, &self.history, commands),
            Event::Paste(text) => {
                self.editor.paste(&text);
                Step::Edit
            }
            Event::Resize(columns, _) => {
                self.width = usize::from(columns).max(1);
                Step::Edit
            }
            _ => return Ok(None),
        };
        match step {
            Step::Edit => {
                self.draw(out, commands)?;
                Ok(None)
            }
            Step::Submit(message) => {
                let layout = layout(&self.editor, commands, self.width, true);
                self.screen.settle(out, &layout, self.width)?;
                self.editor = Editor::default();
                self.remember(&message);
                Ok(Some(ComposerOutcome::Submit(message)))
            }
            Step::Exit => {
                self.screen.erase(out)?;
                self.editor = Editor::default();
                Ok(Some(ComposerOutcome::Exit))
            }
        }
    }

    fn remember(&mut self, message: &str) {
        let message = message.trim();
        if self.history.last().map(String::as_str) == Some(message) {
            return;
        }
        if self.history.len() == HISTORY_LIMIT {
            self.history.remove(0);
        }
        self.history.push(message.to_owned());
    }
}

/// The terminal's width in columns.
fn terminal_width() -> usize {
    // WHY a fallback, not an error: the width only lays the box out, and a
    // terminal that cannot report it still takes input.
    match crossterm::terminal::size() {
        Ok((columns, _)) if columns > 0 => usize::from(columns),
        _ => FALLBACK_WIDTH,
    }
}

/// Have the terminal mark where a paste starts and ends, so its lines are
/// told from typed ones; or have it stop.
pub(super) fn bracketed_paste(on: bool) -> io::Result<()> {
    #[cfg(not(windows))]
    if on {
        crossterm::execute!(io::stdout(), crossterm::event::EnableBracketedPaste)?;
    } else {
        crossterm::execute!(io::stdout(), crossterm::event::DisableBracketedPaste)?;
    }
    #[cfg(windows)]
    let _ = on;
    Ok(())
}

/// A paste as text to send: `\n` for each line end.
pub(super) fn pasted_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// The terminal in raw mode with bracketed paste on, given back on
/// [`RawTerminal::leave`] or, when reading fails or panics, on drop.
#[derive(Debug)]
struct RawTerminal {
    active: bool,
}

impl RawTerminal {
    fn enter() -> io::Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        let terminal = Self { active: true };
        bracketed_paste(true)?;
        // WHY: crossterm's first command turns on the console's VT
        // processing, which the sequences this module writes need.
        #[cfg(windows)]
        crossterm::execute!(io::stdout(), crossterm::cursor::Show)?;
        Ok(terminal)
    }

    fn leave(mut self) -> io::Result<()> {
        self.active = false;
        Self::restore()
    }

    fn restore() -> io::Result<()> {
        let written = Self::reset_screen(&mut io::stdout());
        // WHY raw mode is left even when the write failed: a terminal left
        // raw takes no line input at all.
        let raw = crossterm::terminal::disable_raw_mode();
        written.and(raw)
    }

    fn reset_screen(out: &mut impl Write) -> io::Result<()> {
        out.write_all(format!("{RESET}\x1b[?25h").as_bytes())?;
        #[cfg(not(windows))]
        crossterm::execute!(out, crossterm::event::DisableBracketedPaste)?;
        out.flush()
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        if self.active {
            // WHY ignored: this runs only when reading already failed or
            // panicked, and that failure is the one reported.
            let _ = Self::restore();
        }
    }
}

/// The text being typed and where the cursor is in it.
#[derive(Debug, Default)]
struct Editor {
    /// One `char` per element, so the cursor indexes it directly.
    text: Vec<char>,
    /// Insertion point, `0..=text.len()`.
    cursor: usize,
    /// The earlier message Up and Down show, if any.
    recalled: Option<usize>,
    /// What was typed before Up recalled an earlier message.
    draft: Vec<char>,
}

/// What a key did to the box.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Edit,
    Submit(String),
    Exit,
}

impl Editor {
    fn text(&self) -> String {
        self.text.iter().collect()
    }

    fn set(&mut self, text: Vec<char>) {
        self.cursor = text.len();
        self.text = text;
    }

    fn insert(&mut self, character: char) {
        self.text.insert(self.cursor, character);
        self.cursor += 1;
    }

    fn key(&mut self, key: KeyEvent, history: &[String], commands: &[SlashCommand]) -> Step {
        // WHY: Windows reports releases too; only a press or a repeat types.
        if key.kind == KeyEventKind::Release {
            return Step::Edit;
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            // WHY Ctrl+Alt types: AltGr arrives as both, with the character.
            KeyCode::Char(character) if control == alt => {
                self.insert(character);
                Step::Edit
            }
            KeyCode::Char(character) if control => self.control(character),
            // WHY these too: the TUI adds a line on them (I-101 N8); a
            // terminal that does not report Shift or Ctrl sends plain Enter.
            KeyCode::Enter
                if key.modifiers.intersects(
                    KeyModifiers::ALT | KeyModifiers::SHIFT | KeyModifiers::CONTROL,
                ) =>
            {
                self.insert('\n');
                Step::Edit
            }
            KeyCode::Enter => {
                let message = self.text();
                if message.trim().is_empty() {
                    Step::Edit
                } else {
                    Step::Submit(message)
                }
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.cursor);
                Step::Edit
            }
            KeyCode::Delete if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
                Step::Edit
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                Step::Edit
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.text.len());
                Step::Edit
            }
            KeyCode::Home => {
                self.cursor = 0;
                Step::Edit
            }
            KeyCode::End => {
                self.cursor = self.text.len();
                Step::Edit
            }
            KeyCode::Up => {
                self.recall_older(history);
                Step::Edit
            }
            KeyCode::Down => {
                self.recall_newer(history);
                Step::Edit
            }
            KeyCode::Tab => {
                self.complete(commands);
                Step::Edit
            }
            _ => Step::Edit,
        }
    }

    /// A Ctrl+key: readline's editing keys, and leaving the chat.
    fn control(&mut self, key: char) -> Step {
        match key.to_ascii_lowercase() {
            'c' if self.text.is_empty() => return Step::Exit,
            'c' => {
                self.set(Vec::new());
                self.recalled = None;
            }
            'd' if self.text.is_empty() => return Step::Exit,
            'd' if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
            }
            // WHY Ctrl+J: every terminal sends it, where Shift+Enter often
            // arrives as Enter; Claude Code and opencode add a line on it.
            'j' => self.insert('\n'),
            'a' => self.cursor = 0,
            'e' => self.cursor = self.text.len(),
            'u' => {
                self.text.drain(..self.cursor);
                self.cursor = 0;
            }
            'k' => self.text.truncate(self.cursor),
            'w' => {
                let end = self.cursor;
                let mut start = end;
                while start > 0 && self.text[start - 1].is_whitespace() {
                    start -= 1;
                }
                while start > 0 && !self.text[start - 1].is_whitespace() {
                    start -= 1;
                }
                self.text.drain(start..end);
                self.cursor = start;
            }
            _ => {}
        }
        Step::Edit
    }

    fn paste(&mut self, text: &str) {
        let text = pasted_text(text).replace('\t', TAB);
        for character in text.chars() {
            if character == '\n' || !character.is_control() {
                self.insert(character);
            }
        }
    }

    fn recall_older(&mut self, history: &[String]) {
        let index = match self.recalled {
            None if history.is_empty() => return,
            None => {
                self.draft = self.text.clone();
                history.len() - 1
            }
            Some(index) => index.saturating_sub(1),
        };
        self.recalled = Some(index);
        self.set(history[index].chars().collect());
    }

    fn recall_newer(&mut self, history: &[String]) {
        let Some(index) = self.recalled else {
            return;
        };
        if index + 1 < history.len() {
            self.recalled = Some(index + 1);
            self.set(history[index + 1].chars().collect());
        } else {
            self.recalled = None;
            let draft = std::mem::take(&mut self.draft);
            self.set(draft);
        }
    }

    fn complete(&mut self, commands: &[SlashCommand]) {
        let text = self.text();
        if let Some(command) =
            matching_commands(&text, commands).and_then(|found| found.first().copied())
        {
            self.set(command.name.chars().collect());
        }
    }
}

/// The commands `text` could be the start of, or `None` when no command is
/// being typed.
fn matching_commands<'a>(
    text: &str,
    commands: &'a [SlashCommand],
) -> Option<Vec<&'a SlashCommand>> {
    if !text.starts_with('/') || text.chars().any(char::is_whitespace) {
        return None;
    }
    Some(
        commands
            .iter()
            .filter(|command| command.name.starts_with(text))
            .collect(),
    )
}

/// One drawn row.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    /// A gray row: its lead (the prompt or blanks) and its text.
    Box {
        lead: &'static str,
        text: String,
        placeholder: bool,
    },
    /// The dim line under the box.
    Hint(String),
}

impl Row {
    fn pad() -> Self {
        Row::Box {
            lead: "",
            text: String::new(),
            placeholder: false,
        }
    }
}

/// The rows of one frame and where its cursor goes.
#[derive(Debug, PartialEq, Eq)]
struct Layout {
    rows: Vec<Row>,
    /// Row, and column in terminal cells, of the cursor.
    cursor: (usize, usize),
}

/// The box for `editor` at `width` columns. `sent` lays it out as it stays
/// in the transcript: no placeholder and no hint.
fn layout(editor: &Editor, commands: &[SlashCommand], width: usize, sent: bool) -> Layout {
    let width = width.max(1);
    let (prompt, blank) = if width >= MIN_LEAD_WIDTH {
        (PROMPT, BLANK_LEAD)
    } else {
        ("", "")
    };
    let lead_width = prompt.width();
    // WHY one cell short: the text never touches the box's right edge.
    let text_width = width.saturating_sub(lead_width + 1).max(1);

    let mut rows = vec![Row::pad()];
    let cursor = if editor.text.is_empty() && !sent {
        rows.push(Row::Box {
            lead: prompt,
            text: truncate(PLACEHOLDER, text_width),
            placeholder: true,
        });
        (1, lead_width)
    } else {
        let (lines, (row, column)) = wrap(&editor.text, editor.cursor, text_width);
        for (index, line) in lines.into_iter().enumerate() {
            rows.push(Row::Box {
                lead: if index == 0 { prompt } else { blank },
                text: line,
                placeholder: false,
            });
        }
        (1 + row, lead_width + column)
    };
    rows.push(Row::pad());
    if !sent {
        let indent = " ".repeat(lead_width.min(2));
        rows.push(Row::Hint(fit_hint(
            &format!("{indent}{}", hint(editor, commands)),
            width.saturating_sub(1),
        )));
    }
    Layout { rows, cursor }
}

/// `text` broken into rows of at most `width` cells at its newlines and
/// wherever it fills a row, with the cell `cursor` falls on.
///
/// WHY cells, not chars: a CJK character takes two, and counting it as one
/// overflows the row and shifts the cursor off the text.
fn wrap(text: &[char], cursor: usize, width: usize) -> (Vec<String>, (usize, usize)) {
    let mut rows = vec![String::new()];
    let mut column = 0;
    let mut at = (0, 0);
    for (index, &character) in text.iter().enumerate() {
        if character == '\n' {
            if index == cursor {
                at = (rows.len() - 1, column);
            }
            rows.push(String::new());
            column = 0;
            continue;
        }
        let cells = character.width().unwrap_or(0);
        if column > 0 && column + cells > width {
            rows.push(String::new());
            column = 0;
        }
        if index == cursor {
            at = (rows.len() - 1, column);
        }
        if let Some(row) = rows.last_mut() {
            row.push(character);
        }
        column += cells;
    }
    if cursor >= text.len() {
        // WHY a fresh row: a cursor after a full row would sit on the edge.
        if column >= width {
            rows.push(String::new());
            column = 0;
        }
        at = (rows.len() - 1, column);
    }
    (rows, at)
}

/// What the line under the box says for what is typed.
fn hint(editor: &Editor, commands: &[SlashCommand]) -> String {
    let text = editor.text();
    match matching_commands(&text, commands) {
        Some(found) if found.is_empty() => {
            "no such command; enter sends it as a message".to_owned()
        }
        Some(found) => {
            let listed = found
                .iter()
                .map(|command| format!("{}  {}", command.usage(), command.about))
                .collect::<Vec<_>>()
                .join("    ");
            format!("{listed}    tab completes")
        }
        None if editor.text.is_empty() => {
            "/ for commands    enter to send    ctrl+c to quit".to_owned()
        }
        None => "enter to send    ctrl+c to clear    ctrl+j for a new line".to_owned(),
    }
}

/// What separates the items of a hint: `enter to send`, `ctrl+c to clear`.
const HINT_GAP: &str = "    ";

/// `hint` in at most `width` cells: the items that fit whole, so a narrow
/// terminal drops the last ones rather than showing half a word; a first
/// item wider than the row is cut where it fills it.
fn fit_hint(hint: &str, width: usize) -> String {
    let mut kept = String::new();
    for item in hint.split(HINT_GAP) {
        let longer = if kept.is_empty() {
            item.to_owned()
        } else {
            format!("{kept}{HINT_GAP}{item}")
        };
        if longer.width() > width {
            break;
        }
        kept = longer;
    }
    if kept.is_empty() {
        truncate(hint, width)
    } else {
        kept
    }
}

/// The longest start of `text` that fits in `width` cells.
fn truncate(text: &str, width: usize) -> String {
    let mut used = 0;
    let mut kept = String::new();
    for character in text.chars() {
        let cells = character.width().unwrap_or(0);
        if used + cells > width {
            break;
        }
        used += cells;
        kept.push(character);
    }
    kept
}

/// `row` with its colours, a box row filled out to `width` cells.
fn styled(row: &Row, width: usize) -> String {
    match row {
        Row::Box {
            lead,
            text,
            placeholder,
        } => {
            let fill = " ".repeat(width.saturating_sub(lead.width() + text.width()));
            let lead_style = if lead.trim().is_empty() {
                BOX
            } else {
                BOX_PROMPT
            };
            let text_style = if *placeholder { BOX_FAINT } else { BOX };
            format!("{lead_style}{lead}{text_style}{text}{BOX}{fill}{RESET}")
        }
        Row::Hint(text) => format!("{HINT}{text}{RESET}"),
    }
}

/// Where the drawn frame is, relative to its first row.
#[derive(Debug, Default)]
struct Screen {
    /// The row the terminal cursor was left on.
    cursor_row: usize,
}

impl Screen {
    /// Replace the drawn frame with `layout`, leaving the cursor where it says.
    fn draw(&mut self, out: &mut impl Write, layout: &Layout, width: usize) -> io::Result<()> {
        let mut frame = String::from("\x1b[?25l");
        self.rewind(&mut frame);
        push_rows(&mut frame, layout, width);
        let (row, column) = layout.cursor;
        let below = layout.rows.len().saturating_sub(row + 1);
        if below > 0 {
            frame.push_str(&format!("\x1b[{below}A"));
        }
        frame.push('\r');
        if column > 0 {
            frame.push_str(&format!("\x1b[{column}C"));
        }
        frame.push_str("\x1b[?25h");
        self.cursor_row = row;
        out.write_all(frame.as_bytes())?;
        out.flush()
    }

    /// Replace the drawn frame with the sent box and move below it.
    fn settle(&mut self, out: &mut impl Write, layout: &Layout, width: usize) -> io::Result<()> {
        let mut frame = String::new();
        self.rewind(&mut frame);
        push_rows(&mut frame, layout, width);
        frame.push_str("\r\n");
        self.cursor_row = 0;
        out.write_all(frame.as_bytes())?;
        out.flush()
    }

    /// Clear the drawn frame, leaving the cursor where it began.
    fn erase(&mut self, out: &mut impl Write) -> io::Result<()> {
        let mut frame = String::new();
        self.rewind(&mut frame);
        self.cursor_row = 0;
        out.write_all(frame.as_bytes())?;
        out.flush()
    }

    /// Back to the frame's first row, clearing it and everything below.
    fn rewind(&self, frame: &mut String) {
        if self.cursor_row > 0 {
            frame.push_str(&format!("\x1b[{}A", self.cursor_row));
        }
        frame.push_str("\r\x1b[J");
    }
}

fn push_rows(frame: &mut String, layout: &Layout, width: usize) {
    for (index, row) in layout.rows.iter().enumerate() {
        if index > 0 {
            frame.push_str("\r\n");
        }
        frame.push_str(&styled(row, width));
    }
}

#[cfg(test)]
mod tests {
    /// T-496: a resumed chat closes the box for another client's turn; what
    /// was typed is in the next one, and a sent message leaves none.
    #[test]
    fn a_box_closed_before_it_was_sent_keeps_its_draft() {
        let mut composer = Composer {
            width: 40,
            ..Composer::default()
        };
        let mut out = Vec::new();
        let mut step = |composer: &mut Composer, event| {
            out.clear();
            let outcome = composer.step(&mut out, event, &[]).unwrap();
            (outcome, visible(std::str::from_utf8(&out).unwrap()))
        };
        step(&mut composer, Event::Paste("one\rtwo".into()));

        composer.step_aside().unwrap();
        composer.add_to_draft(" three");
        let (outcome, drawn) = step(&mut composer, Event::Resize(40, 24));
        assert_eq!(outcome, None);
        assert!(drawn.contains("two three"), "{drawn}");

        let (outcome, _) = step(&mut composer, Event::Key(press(KeyCode::Enter)));
        let sent = ComposerOutcome::Submit("one\ntwo three".into());
        assert_eq!(outcome, Some(sent));
        let (_, drawn) = step(&mut composer, Event::Resize(40, 24));
        assert!(!drawn.contains("two"), "{drawn}");
    }

    use super::*;

    const COMMANDS: &[SlashCommand] = &[
        SlashCommand::new("/help", "", "Show slash commands"),
        SlashCommand::new("/undo", "", "Take back the last turn"),
        SlashCommand::new("/exit", "", "Leave koteli"),
    ];

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(character: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL)
    }

    fn typed(text: &str) -> Editor {
        let mut editor = Editor::default();
        for character in text.chars() {
            editor.key(press(KeyCode::Char(character)), &[], COMMANDS);
        }
        editor
    }

    fn box_texts(layout: &Layout) -> Vec<(&'static str, &str)> {
        layout
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Box { lead, text, .. } => Some((*lead, text.as_str())),
                Row::Hint(_) => None,
            })
            .collect()
    }

    fn hint_of(layout: &Layout) -> &str {
        match layout.rows.last() {
            Some(Row::Hint(text)) => text,
            other => panic!("the last row is not a hint: {other:?}"),
        }
    }

    /// `text` without its escape sequences.
    fn visible(text: &str) -> String {
        let mut kept = String::new();
        let mut characters = text.chars();
        while let Some(character) = characters.next() {
            if character == '\x1b' {
                for next in characters.by_ref() {
                    if ('@'..='~').contains(&next) && next != '[' {
                        break;
                    }
                }
            } else {
                kept.push(character);
            }
        }
        kept
    }

    #[test]
    fn an_empty_box_is_three_gray_rows_with_the_placeholder_and_a_hint() {
        let layout = layout(&Editor::default(), COMMANDS, 80, false);

        assert_eq!(
            box_texts(&layout),
            [("", ""), (PROMPT, PLACEHOLDER), ("", "")]
        );
        assert!(matches!(
            layout.rows[1],
            Row::Box {
                placeholder: true,
                ..
            }
        ));
        assert_eq!(layout.cursor, (1, 3));
        assert_eq!(
            hint_of(&layout),
            "  / for commands    enter to send    ctrl+c to quit"
        );
    }

    #[test]
    fn typed_text_replaces_the_placeholder_and_moves_the_cursor() {
        let layout = layout(&typed("hello"), COMMANDS, 40, false);

        assert_eq!(box_texts(&layout), [("", ""), (PROMPT, "hello"), ("", "")]);
        assert!(matches!(
            layout.rows[1],
            Row::Box {
                placeholder: false,
                ..
            }
        ));
        assert_eq!(layout.cursor, (1, 8));
        // At 40 columns the hint keeps the items that fit whole.
        assert_eq!(hint_of(&layout), "  enter to send    ctrl+c to clear");
        assert_eq!(
            hint_of(&super::layout(&typed("hello"), COMMANDS, 80, false)),
            "  enter to send    ctrl+c to clear    ctrl+j for a new line"
        );
    }

    #[test]
    fn long_text_wraps_and_the_box_grows() {
        // 12 columns leave 8 cells for text: the lead takes 3, the edge 1.
        let layout = layout(&typed("abcdefghij"), COMMANDS, 12, false);

        assert_eq!(
            box_texts(&layout),
            [("", ""), (PROMPT, "abcdefgh"), (BLANK_LEAD, "ij"), ("", "")]
        );
        assert_eq!(layout.cursor, (2, 5));
    }

    #[test]
    fn wide_characters_wrap_by_their_cells() {
        let layout = layout(&typed("日本語テキスト"), COMMANDS, 12, false);

        assert_eq!(
            box_texts(&layout),
            [
                ("", ""),
                (PROMPT, "日本語テ"),
                (BLANK_LEAD, "キスト"),
                ("", "")
            ]
        );
        assert_eq!(layout.cursor, (2, 9));
    }

    #[test]
    fn a_cursor_after_a_full_row_starts_the_next_row() {
        let layout = layout(&typed("abcdefgh"), COMMANDS, 12, false);

        assert_eq!(
            box_texts(&layout),
            [("", ""), (PROMPT, "abcdefgh"), (BLANK_LEAD, ""), ("", "")]
        );
        assert_eq!(layout.cursor, (2, 3));
    }

    #[test]
    fn a_cursor_moved_back_sits_on_its_character() {
        let mut editor = typed("abcdefghij");
        editor.key(press(KeyCode::Home), &[], COMMANDS);
        for _ in 0..9 {
            editor.key(press(KeyCode::Right), &[], COMMANDS);
        }

        assert_eq!(layout(&editor, COMMANDS, 12, false).cursor, (2, 4));
    }

    #[test]
    fn pasted_newlines_start_rows_and_tabs_become_spaces() {
        let mut editor = Editor::default();
        editor.paste("one\r\ntwo\tthree\x07");

        assert_eq!(editor.text(), "one\ntwo    three");
        assert_eq!(
            box_texts(&layout(&editor, COMMANDS, 40, false)),
            [
                ("", ""),
                (PROMPT, "one"),
                (BLANK_LEAD, "two    three"),
                ("", "")
            ]
        );
    }

    #[test]
    fn a_very_narrow_box_drops_the_prompt() {
        let layout = layout(&typed("abcdef"), COMMANDS, 5, false);

        assert_eq!(
            box_texts(&layout),
            [("", ""), ("", "abcd"), ("", "ef"), ("", "")]
        );
    }

    #[test]
    fn the_sent_box_keeps_the_text_without_placeholder_or_hint() {
        let layout = layout(&typed("hello"), COMMANDS, 40, true);

        assert_eq!(layout.rows.len(), 3);
        assert_eq!(box_texts(&layout), [("", ""), (PROMPT, "hello"), ("", "")]);
    }

    #[test]
    fn every_box_row_fills_the_width_in_gray_and_resets_after() {
        let layout = layout(&typed("日本語 and ascii"), COMMANDS, 30, false);

        for row in &layout.rows {
            let drawn = styled(row, 30);
            assert!(drawn.ends_with(RESET), "{drawn:?}");
            if let Row::Box { .. } = row {
                assert!(drawn.starts_with("\x1b[0;"), "{drawn:?}");
                assert!(drawn.contains("48;5;236"), "{drawn:?}");
                assert_eq!(visible(&drawn).width(), 30, "{drawn:?}");
            } else {
                assert!(!drawn.contains("48;5;236"), "{drawn:?}");
                assert!(visible(&drawn).width() < 30, "{drawn:?}");
            }
        }
    }

    #[test]
    fn enter_sends_text_and_ignores_a_blank_box() {
        let mut editor = typed("  ");
        assert_eq!(editor.key(press(KeyCode::Enter), &[], COMMANDS), Step::Edit);

        let mut editor = typed("fix the build");
        assert_eq!(
            editor.key(press(KeyCode::Enter), &[], COMMANDS),
            Step::Submit("fix the build".into())
        );
    }

    /// I-101 N8: Ctrl+J, which every terminal sends, and Alt+Enter add a
    /// line where the cursor is, as in the TUI, Claude Code, and opencode.
    #[test]
    fn ctrl_j_and_alt_enter_add_a_line_instead_of_sending() {
        let mut editor = typed("fix it");
        assert_eq!(editor.key(ctrl('j'), &[], COMMANDS), Step::Edit);
        for character in "then test".chars() {
            editor.key(press(KeyCode::Char(character)), &[], COMMANDS);
        }
        assert_eq!(
            editor.key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
                &[],
                COMMANDS
            ),
            Step::Edit
        );
        editor.key(press(KeyCode::Char('!')), &[], COMMANDS);

        assert_eq!(
            editor.key(press(KeyCode::Enter), &[], COMMANDS),
            Step::Submit("fix it\nthen test\n!".into())
        );
    }

    #[test]
    fn ctrl_c_clears_text_and_leaves_from_an_empty_box() {
        let mut editor = typed("draft");
        assert_eq!(editor.key(ctrl('c'), &[], COMMANDS), Step::Edit);
        assert_eq!(editor.text(), "");
        assert_eq!(editor.key(ctrl('c'), &[], COMMANDS), Step::Exit);
    }

    #[test]
    fn ctrl_d_deletes_forward_and_leaves_from_an_empty_box() {
        let mut editor = typed("ab");
        editor.key(press(KeyCode::Home), &[], COMMANDS);
        assert_eq!(editor.key(ctrl('d'), &[], COMMANDS), Step::Edit);
        assert_eq!(editor.text(), "b");

        let mut editor = Editor::default();
        assert_eq!(editor.key(ctrl('d'), &[], COMMANDS), Step::Exit);
    }

    #[test]
    fn readline_keys_edit_around_the_cursor() {
        let mut editor = typed("one two three");
        editor.key(ctrl('w'), &[], COMMANDS);
        assert_eq!(editor.text(), "one two ");
        editor.key(ctrl('a'), &[], COMMANDS);
        editor.key(press(KeyCode::Delete), &[], COMMANDS);
        assert_eq!(editor.text(), "ne two ");
        editor.key(ctrl('e'), &[], COMMANDS);
        editor.key(press(KeyCode::Backspace), &[], COMMANDS);
        assert_eq!(editor.text(), "ne two");
        editor.key(press(KeyCode::Left), &[], COMMANDS);
        editor.key(ctrl('k'), &[], COMMANDS);
        assert_eq!(editor.text(), "ne tw");
        editor.key(ctrl('u'), &[], COMMANDS);
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn released_keys_and_alt_letters_do_not_type_but_altgr_does() {
        let mut editor = Editor::default();
        let mut release = press(KeyCode::Char('x'));
        release.kind = KeyEventKind::Release;
        editor.key(release, &[], COMMANDS);
        editor.key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT),
            &[],
            COMMANDS,
        );
        assert_eq!(editor.text(), "");

        editor.key(
            KeyEvent::new(
                KeyCode::Char('@'),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
            ),
            &[],
            COMMANDS,
        );
        assert_eq!(editor.text(), "@");
    }

    #[test]
    fn a_slash_lists_the_commands_and_tab_completes_the_first_match() {
        let editor = typed("/");
        assert_eq!(
            hint_of(&layout(&editor, COMMANDS, 200, false)),
            "  /help  Show slash commands    /undo  Take back the last turn    \
             /exit  Leave koteli    tab completes"
        );

        let mut editor = typed("/un");
        assert_eq!(
            hint_of(&layout(&editor, COMMANDS, 200, false)),
            "  /undo  Take back the last turn    tab completes"
        );
        editor.key(press(KeyCode::Tab), &[], COMMANDS);
        assert_eq!(editor.text(), "/undo");
        assert_eq!(editor.cursor, 5);
    }

    #[test]
    fn an_unknown_command_says_it_is_sent_as_a_message_and_tab_keeps_it() {
        let mut editor = typed("/zz");
        assert_eq!(
            hint_of(&layout(&editor, COMMANDS, 80, false)),
            "  no such command; enter sends it as a message"
        );
        editor.key(press(KeyCode::Tab), &[], COMMANDS);
        assert_eq!(editor.text(), "/zz");

        // A message that starts with a slash is not a command being typed.
        let editor = typed("/etc is read only");
        assert_eq!(
            hint_of(&layout(&editor, COMMANDS, 80, false)),
            "  enter to send    ctrl+c to clear    ctrl+j for a new line"
        );
    }

    #[test]
    fn up_and_down_step_through_history_and_back_to_the_draft() {
        let history = vec!["first".to_owned(), "second".to_owned()];
        let mut editor = typed("draft");

        editor.key(press(KeyCode::Up), &history, COMMANDS);
        assert_eq!(editor.text(), "second");
        editor.key(press(KeyCode::Up), &history, COMMANDS);
        editor.key(press(KeyCode::Up), &history, COMMANDS);
        assert_eq!(editor.text(), "first");
        editor.key(press(KeyCode::Down), &history, COMMANDS);
        assert_eq!(editor.text(), "second");
        editor.key(press(KeyCode::Down), &history, COMMANDS);
        assert_eq!(editor.text(), "draft");
        assert_eq!(editor.cursor, 5);

        let mut editor = typed("kept");
        editor.key(press(KeyCode::Up), &[], COMMANDS);
        assert_eq!(editor.text(), "kept");
    }

    #[test]
    fn history_keeps_trimmed_messages_once_in_a_row_up_to_its_limit() {
        let mut composer = Composer::default();
        composer.remember("  same ");
        composer.remember("same");
        assert_eq!(composer.history, ["same"]);

        for index in 0..HISTORY_LIMIT {
            composer.remember(&index.to_string());
        }
        assert_eq!(composer.history.len(), HISTORY_LIMIT);
        assert_eq!(composer.history[0], "0");
    }

    #[test]
    fn a_redraw_returns_to_the_first_row_and_clears_before_drawing() {
        let mut screen = Screen::default();
        let mut out = Vec::new();
        screen
            .draw(
                &mut out,
                &layout(&typed("abcdefghij"), COMMANDS, 12, false),
                12,
            )
            .unwrap();
        let first = String::from_utf8(out).unwrap();
        assert!(first.starts_with("\x1b[?25l\r\x1b[J"), "{first:?}");
        // Five rows drawn, the cursor on the third: two up from the hint.
        assert!(first.ends_with("\x1b[2A\r\x1b[5C\x1b[?25h"), "{first:?}");

        let mut out = Vec::new();
        screen
            .draw(
                &mut out,
                &layout(&Editor::default(), COMMANDS, 12, false),
                12,
            )
            .unwrap();
        let second = String::from_utf8(out).unwrap();
        assert!(second.starts_with("\x1b[?25l\x1b[2A\r\x1b[J"), "{second:?}");
    }

    #[test]
    fn a_sent_box_ends_on_the_line_below_it_and_an_erase_clears_it() {
        let mut screen = Screen::default();
        let mut out = Vec::new();
        screen
            .draw(&mut out, &layout(&typed("hi"), COMMANDS, 20, false), 20)
            .unwrap();
        let mut out = Vec::new();
        screen
            .settle(&mut out, &layout(&typed("hi"), COMMANDS, 20, true), 20)
            .unwrap();
        let settled = String::from_utf8(out).unwrap();
        assert!(settled.starts_with("\x1b[1A\r\x1b[J"), "{settled:?}");
        assert!(settled.ends_with(&format!("{RESET}\r\n")), "{settled:?}");
        assert_eq!(visible(&settled).matches("\r\n").count(), 3);
        assert!(!visible(&settled).contains("enter to send"));

        let mut screen = Screen::default();
        screen
            .draw(
                &mut Vec::new(),
                &layout(&typed("hi"), COMMANDS, 20, false),
                20,
            )
            .unwrap();
        let mut out = Vec::new();
        screen.erase(&mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "\x1b[1A\r\x1b[J");
    }
}
