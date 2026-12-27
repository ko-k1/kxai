//! A chat turn drawn as rows, the way the demo on ai.kxki.dev draws one:
//!
//! ```text
//! ◆ thinking planning the change across 2 files
//! ✓ grep_code "fn send" src/**/*.rs   3 matches
//! ? bash cargo test --workspace   allow? [y/N] y
//! ✓ bash cargo test --workspace   42 lines
//!
//! ● done · 2 files changed · 18.4k tokens · 41.2s
//! ```
//!
//! WHY one row per step: a turn's tool traffic is context, not content. The
//! user reads the answer and glances at the steps; the full output stays in
//! the conversation the agent keeps. A thought folds to its first line until
//! `/thinking` asks for it whole.
//!
//! On a terminal a running step is one row at the bottom whose spinner turns,
//! rewritten in place as the step ends; anything else printed meanwhile lands
//! above it. Piped, each row is written once, when its step ends.

use std::collections::BTreeSet;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use koteli_protocol::tool_summary::{
    command_exit_code, count_summary, tool_failure_summary, tool_success_summary,
};
use koteli_protocol::{duration_label, tokens_label};
use serde_json::Value;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// How often a running row's spinner turns.
pub(super) const SPIN_EVERY: Duration = Duration::from_millis(100);
const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Between a row's argument and its result.
const GAP: &str = "   ";
/// The narrowest an argument is cut to; a row narrower than that wraps.
const MIN_ARG_CELLS: usize = 12;
/// The room a row gets when stdout is not a terminal, in cells.
const PIPED_ROW_CELLS: usize = 200;
/// Clears from the cursor to the end of its line.
const ERASE_LINE: &str = "\x1b[K";

/// The colours of the site's dark theme.
mod colour {
    pub(super) const OK: &str = "\x1b[38;2;74;222;128m";
    pub(super) const WARN: &str = "\x1b[38;2;251;191;36m";
    pub(super) const FAIL: &str = "\x1b[38;2;248;113;113m";
    /// A thought's mark and a running step's spinner.
    pub(super) const MARK: &str = "\x1b[38;2;222;214;255m";
    pub(super) const BOLD: &str = "\x1b[1m";
    pub(super) const ARG: &str = "\x1b[38;2;169;163;208m";
    pub(super) const SUBTLE: &str = "\x1b[38;2;138;131;182m";
    pub(super) const THINK_LABEL: &str = "\x1b[3;38;2;169;163;208m";
    pub(super) const THOUGHT: &str = "\x1b[3;38;2;138;131;182m";
    pub(super) const RESET: &str = "\x1b[0m";
}

#[derive(Debug, Clone, Copy)]
enum Mark {
    Ok,
    Failed,
    Ask,
    Thought,
    Done,
    Spin(usize),
}

impl Mark {
    fn glyph(self) -> char {
        match self {
            Self::Ok => '✓',
            Self::Failed => '✗',
            Self::Ask => '?',
            Self::Thought => '◆',
            Self::Done => '●',
            Self::Spin(frame) => SPINNER[frame % SPINNER.len()],
        }
    }

    fn colour(self) -> &'static str {
        match self {
            Self::Ok | Self::Done => colour::OK,
            Self::Failed => colour::FAIL,
            Self::Ask => colour::WARN,
            Self::Thought | Self::Spin(_) => colour::MARK,
        }
    }
}

/// How much of a row's argument fits.
#[derive(Debug, Clone, Copy)]
enum Room {
    /// The row should fit these cells; its argument is cut, but not below
    /// [`MIN_ARG_CELLS`].
    Fit(usize),
    /// The row must fit these cells, or it cannot be redrawn in place.
    Strict(usize),
    /// Nothing is cut: a question shows what it asks about in full.
    Whole,
}

/// One step: `mark label argument   tail`.
struct Row<'a> {
    mark: Mark,
    label: &'a str,
    label_style: &'static str,
    arg: &'a str,
    arg_style: &'static str,
    tail: &'a str,
    tail_style: &'static str,
}

impl<'a> Row<'a> {
    fn tool(mark: Mark, name: &'a str, arg: &'a str, result: &'a str) -> Self {
        Self {
            mark,
            label: name,
            label_style: colour::BOLD,
            arg,
            arg_style: colour::ARG,
            tail: result,
            tail_style: colour::SUBTLE,
        }
    }

    fn thought(mark: Mark, summary: &'a str, hint: &'a str) -> Self {
        Self {
            mark,
            label: "thinking",
            label_style: colour::THINK_LABEL,
            arg: summary,
            arg_style: colour::SUBTLE,
            tail: hint,
            tail_style: colour::SUBTLE,
        }
    }

    fn draw(&self, styled: bool, room: Room) -> String {
        let tail_cells = if self.tail.is_empty() {
            0
        } else {
            GAP.len() + self.tail.width()
        };
        let fixed = 2 + self.label.width() + usize::from(!self.arg.is_empty()) + tail_cells;
        let (label, arg) = match room {
            Room::Whole => (self.label.to_owned(), self.arg.to_owned()),
            Room::Fit(cells) => (
                self.label.to_owned(),
                fit(self.arg, cells.saturating_sub(fixed).max(MIN_ARG_CELLS)),
            ),
            Room::Strict(cells) => (
                fit(self.label, cells.saturating_sub(2)),
                fit(self.arg, cells.saturating_sub(fixed)),
            ),
        };
        let mut line = String::new();
        paint(
            &mut line,
            styled,
            self.mark.colour(),
            &self.mark.glyph().to_string(),
        );
        line.push(' ');
        paint(&mut line, styled, self.label_style, &label);
        if !arg.is_empty() {
            line.push(' ');
            paint(&mut line, styled, self.arg_style, &arg);
        }
        // A strict row keeps its tail only when nothing had to be cut.
        let tail_fits = !matches!(room, Room::Strict(cells) if fixed + self.arg.width() > cells);
        if !self.tail.is_empty() && tail_fits {
            line.push_str(GAP);
            paint(&mut line, styled, self.tail_style, self.tail);
        }
        line
    }
}

fn paint(line: &mut String, styled: bool, style: &str, text: &str) {
    if styled {
        line.push_str(style);
        line.push_str(text);
        line.push_str(colour::RESET);
    } else {
        line.push_str(text);
    }
}

/// `text` cut to `cells` terminal cells, ending in `…` when cut.
fn fit(text: &str, cells: usize) -> String {
    if text.width() <= cells {
        return text.to_owned();
    }
    let mut kept = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width + 1 > cells {
            break;
        }
        kept.push(ch);
        used += width;
    }
    if cells > 0 {
        kept.push('…');
    }
    kept
}

/// Text a tool or model wrote, made safe for one row: whitespace runs become
/// one space, and control characters (escape sequences among them) go.
fn one_line(text: &str) -> String {
    text.split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|ch| !ch.is_control())
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text a tool or model wrote, made safe for the terminal but kept on its
/// lines.
fn lines_only(text: &str) -> String {
    text.chars()
        .map(|ch| if ch == '\t' { ' ' } else { ch })
        .filter(|ch| *ch == '\n' || !ch.is_control())
        .collect()
}

/// What a call works on, in a few words: the path it reads, the command it
/// runs, the pattern it searches for.
fn tool_argument(name: &str, args: &Value) -> String {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let strings = |key: &str| {
        args.get(key)
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .filter(|items| !items.is_empty())
    };
    let named = match name {
        "read_file" | "write_file" | "edit_file" => text("path").map(str::to_owned),
        "bash" | "run_command" => text("command").map(str::to_owned).or_else(|| {
            text("program").map(|program| {
                std::iter::once(program)
                    .chain(strings("args").unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        }),
        "grep_code" => text("pattern").map(|pattern| match text("path_glob") {
            Some(glob) => format!("\"{pattern}\" {glob}"),
            None => format!("\"{pattern}\""),
        }),
        "search_files" => text("pattern").map(str::to_owned),
        "find_symbol" | "find_references" => text("name").map(str::to_owned),
        "call_graph" => text("symbol").map(|symbol| match text("direction") {
            Some(direction) => format!("{symbol} ({direction})"),
            None => symbol.to_owned(),
        }),
        "module_graph" => text("module").map(str::to_owned),
        "run_coding_task" => strings("targets")
            .map(|targets| targets.join(", "))
            .or_else(|| text("description").map(str::to_owned)),
        "learn_add" => text("content").map(str::to_owned),
        "learn_search" => text("query").map(str::to_owned),
        // An explorer's prompt, or each change part's files.
        "agent" => text("prompt").map(str::to_owned).or_else(|| {
            let parts = koteli_application::chat_tools::change_parts(args)?;
            let files: Vec<String> = parts
                .iter()
                .map(|part| {
                    part.get("files")
                        .and_then(Value::as_array)
                        .map(|files| {
                            files
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default()
                })
                .collect();
            Some(files.join(" | "))
        }),
        _ => None,
    };
    let shown = named.unwrap_or_else(|| match args {
        Value::Object(fields) if fields.is_empty() => String::new(),
        Value::Null => String::new(),
        other => other.to_string(),
    });
    one_line(&shown)
}

/// What a file tool says it did, less the path its row already shows:
/// `1 replacement at line 12`, `42 lines`.
fn file_tool_result(name: &str, output: &str) -> Option<String> {
    let first = output.lines().next()?.trim();
    match name {
        "edit_file" => first
            .split_once(" (")
            .map(|(_, done)| done.trim_end_matches(')').to_owned()),
        "write_file" => first
            .strip_prefix("wrote ")
            .and_then(|rest| rest.split_once(" to "))
            .map(|(lines, _)| lines.to_owned()),
        _ => None,
    }
}

/// A thought's first line, without the markdown a reasoning summary often
/// opens with (`**Planning the change**`).
fn thought_summary(text: &str) -> String {
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    one_line(
        first
            .trim_start_matches('#')
            .trim()
            .trim_matches('*')
            .trim(),
    )
}

/// The last row of a turn: `done · 2 files changed · 18.4k tokens · 41.2s`.
fn done_text(files: usize, tokens: u64, elapsed: Option<Duration>) -> String {
    let mut parts = vec!["done".to_owned()];
    if files > 0 {
        parts.push(count_summary(files, "file changed", "files changed"));
    }
    if tokens > 0 {
        parts.push(format!("{} tokens", tokens_label(tokens)));
    }
    if let Some(elapsed) = elapsed {
        parts.push(duration_label(
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        ));
    }
    parts.join(" · ")
}

/// A tool call still running.
struct Call {
    id: String,
    name: String,
    arg: String,
    args: Value,
}

/// What one turn has shown so far.
#[derive(Default)]
struct Turn {
    /// When this terminal sent the turn; unknown for a turn it only follows.
    started: Option<Instant>,
    tokens: u64,
    /// The files the turn's own writes and merged coding tasks changed.
    files: BTreeSet<String>,
    /// Running calls, oldest first.
    calls: Vec<Call>,
    /// The thought streaming now, as far as it came.
    thinking: Option<String>,
    thoughts: Vec<String>,
    frame: usize,
}

/// The chat as the terminal shows it, across turns.
pub(super) struct ChatView<W: Write = io::Stdout> {
    out: W,
    /// Colours, the spinner, and rows fitted to the width: stdout is a
    /// terminal.
    styled: bool,
    /// The terminal shows what is typed, answers included: stdin is one.
    echoes: bool,
    /// Stands in for the terminal's width in tests.
    width: Option<usize>,
    show_thinking: bool,
    /// Whether a folded thought has said how to unfold it yet.
    taught_thinking: bool,
    /// The last turn's thoughts, for `/thinking` to show whole.
    last_thoughts: Vec<String>,
    turn: Turn,
    /// The cursor is after text that did not end its line.
    mid_line: bool,
    /// A running row is drawn on the cursor's line, to be redrawn in place.
    status: bool,
}

impl ChatView<io::Stdout> {
    pub(super) fn for_this_terminal() -> Self {
        Self::new(
            io::stdout(),
            io::stdout().is_terminal(),
            io::stdin().is_terminal(),
        )
    }
}

impl<W: Write> ChatView<W> {
    fn new(out: W, styled: bool, echoes: bool) -> Self {
        Self {
            out,
            styled,
            echoes,
            width: None,
            show_thinking: false,
            taught_thinking: false,
            last_thoughts: Vec::new(),
            turn: Turn::default(),
            mid_line: false,
            status: false,
        }
    }

    /// A view that writes plain rows to `out`, as when piped.
    #[cfg(test)]
    pub(super) fn plain(out: W) -> Self {
        Self::new(out, false, false)
    }

    #[cfg(test)]
    pub(super) fn on_terminal(out: W, width: usize) -> Self {
        Self {
            width: Some(width),
            ..Self::new(out, true, true)
        }
    }

    #[cfg(test)]
    pub(super) fn written(&self) -> &W {
        &self.out
    }

    /// A turn starts; `own` is whether this terminal sent it, so its time is
    /// this terminal's to tell.
    pub(super) fn begin_turn(&mut self, own: bool) {
        self.turn = Turn {
            started: own.then(Instant::now),
            ..Turn::default()
        };
    }

    /// Whether a spinner is on screen to turn.
    pub(super) fn spinning(&self) -> bool {
        self.status
    }

    pub(super) fn spin(&mut self) -> io::Result<()> {
        self.turn.frame = self.turn.frame.wrapping_add(1);
        if self.status {
            self.draw_status()?;
        }
        self.out.flush()
    }

    pub(super) fn token(&mut self, text: &str) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.settle_thought()?;
        self.clear_status()?;
        self.out.write_all(text.as_bytes())?;
        self.mid_line = !text.ends_with('\n');
        self.out.flush()
    }

    pub(super) fn thought_delta(&mut self, text: &str) -> io::Result<()> {
        let first = self.turn.thinking.is_none();
        self.turn.thinking.get_or_insert_default().push_str(text);
        if self.show_thinking {
            if first {
                self.start_row()?;
                let header = Row::thought(Mark::Thought, "", "").draw(self.styled, Room::Whole);
                writeln!(self.out, "{header}")?;
            }
            self.write_thought(text)?;
        } else if first {
            self.clear_status()?;
            self.end_line()?;
            self.draw_status()?;
        }
        self.out.flush()
    }

    pub(super) fn thought_completed(&mut self, text: &str) -> io::Result<()> {
        let streamed = self.turn.thinking.take().unwrap_or_default();
        self.complete_thought(&streamed, text)?;
        self.out.flush()
    }

    /// A retry threw away the partial response, the thought with it.
    pub(super) fn discard_partial(&mut self) {
        self.turn.thinking = None;
    }

    pub(super) fn tool_call(&mut self, id: &str, name: &str, args: Value) -> io::Result<()> {
        self.settle_thought()?;
        self.turn.calls.push(Call {
            id: id.to_owned(),
            name: one_line(name),
            arg: tool_argument(name, &args),
            args,
        });
        self.clear_status()?;
        self.end_line()?;
        self.draw_status()?;
        self.out.flush()
    }

    pub(super) fn tool_success(&mut self, id: &str, output: &str) -> io::Result<()> {
        let call = self.take_call(id);
        let name = call.as_ref().map_or("tool", |call| call.name.as_str());
        let arg = call.as_ref().map_or("", |call| call.arg.as_str());
        // A command that ran but failed is still a failure to the reader.
        let failed = matches!(name, "bash" | "run_command")
            && command_exit_code(output).is_some_and(|code| code != "0");
        let summary = one_line(
            &file_tool_result(name, output).unwrap_or_else(|| tool_success_summary(name, output)),
        );
        let mark = if failed { Mark::Failed } else { Mark::Ok };
        let line = Row::tool(mark, name, arg, &summary).draw(self.styled, self.room());
        if let Some(call) = call.as_ref().filter(|_| !failed) {
            self.note_changes(call, &summary);
        }
        self.write_line(&line)
    }

    pub(super) fn tool_error(&mut self, id: &str, name: &str, error: &str) -> io::Result<()> {
        let call = self.take_call(id);
        let name = call
            .as_ref()
            .map_or_else(|| one_line(name), |call| call.name.clone());
        let arg = call.as_ref().map_or("", |call| call.arg.as_str());
        let summary = tool_failure_summary(&name, error)
            .map(|summary| one_line(&summary))
            .unwrap_or_else(|| "failed".to_owned());
        let line = Row::tool(Mark::Failed, &name, arg, &summary).draw(self.styled, self.room());
        self.write_line(&line)
    }

    /// A line between rows, e.g. a delegated task's progress or another
    /// client's message.
    pub(super) fn note(&mut self, text: &str) -> io::Result<()> {
        self.write_line(text)
    }

    /// A delegated task's progress, one line under the steps: `  … line`.
    /// Whether `id` is a running `agent` call, whose progress lines are its
    /// agents' steps.
    pub(super) fn runs_agent(&self, id: &str) -> bool {
        self.turn
            .calls
            .iter()
            .any(|call| call.id == id && call.name == "agent")
    }

    pub(super) fn progress(&mut self, line: &str) -> io::Result<()> {
        let text = format!("  … {}", one_line(line));
        let text = match self.cells() {
            Some(cells) => fit(&text, cells),
            None => text,
        };
        let mut row = String::new();
        paint(&mut row, self.styled, colour::SUBTLE, &text);
        self.write_line(&row)
    }

    /// A line on stderr, kept off the running row.
    pub(super) fn warn(&mut self, text: &str) -> io::Result<()> {
        self.clear_status()?;
        self.end_line()?;
        self.out.flush()?;
        eprintln!("{text}");
        self.draw_status()?;
        self.out.flush()
    }

    /// Ask a question and leave the cursor after `hint` for the answer.
    ///
    /// A question about a running call is that call's row with the answers
    /// after it (`? bash cargo test   allow? [y/N]`); any other shows
    /// `question` and `details` whole.
    pub(super) fn ask(
        &mut self,
        id: &str,
        question: &str,
        details: &str,
        hint: &str,
    ) -> io::Result<()> {
        self.settle_thought()?;
        self.start_row()?;
        let line = match self.turn.calls.iter().find(|call| call.id == id) {
            Some(call) => {
                let answers = format!("allow? {hint}");
                let mut row = Row::tool(Mark::Ask, &call.name, &call.arg, &answers);
                row.tail_style = colour::WARN;
                row.draw(self.styled, Room::Whole)
            }
            None => {
                let mut line = String::new();
                paint(&mut line, self.styled, colour::WARN, "?");
                // The first part follows the mark; the next starts a line.
                let mut separator = ' ';
                for text in [question, details] {
                    let text = lines_only(text.trim());
                    if !text.is_empty() {
                        line.push(separator);
                        line.push_str(&text);
                        separator = '\n';
                    }
                }
                line.push(' ');
                paint(&mut line, self.styled, colour::WARN, hint);
                line
            }
        };
        write!(self.out, "{line} ")?;
        self.mid_line = true;
        self.out.flush()
    }

    /// The answer to [`Self::ask`] was read. A terminal showed it as it was
    /// typed; piped, it is written so the question reads answered.
    pub(super) fn answered(&mut self, answer: &str) -> io::Result<()> {
        if !self.echoes {
            writeln!(self.out, "{}", one_line(answer))?;
        }
        self.mid_line = false;
        self.out.flush()
    }

    pub(super) fn token_usage(&mut self, tokens: u64) {
        self.turn.tokens = tokens;
    }

    /// The turn finished normally.
    pub(super) fn done(&mut self) -> io::Result<()> {
        self.settle_thought()?;
        let text = done_text(
            self.turn.files.len(),
            self.turn.tokens,
            self.turn.started.map(|started| started.elapsed()),
        );
        let mut line = String::new();
        paint(&mut line, self.styled, Mark::Done.colour(), "●");
        line.push(' ');
        paint(&mut line, self.styled, colour::BOLD, &text);
        self.start_row()?;
        writeln!(self.out, "\n{line}")?;
        self.draw_status()?;
        self.out.flush()
    }

    /// The turn's stream ended, finished or not.
    pub(super) fn end_turn(&mut self) -> io::Result<()> {
        self.settle_thought()?;
        self.turn.calls.clear();
        self.clear_status()?;
        self.end_line()?;
        self.last_thoughts = std::mem::take(&mut self.turn.thoughts);
        self.out.flush()
    }

    /// `/thinking`: show thoughts whole from now on, the last turn's at
    /// once, or fold them again.
    pub(super) fn toggle_thinking(&mut self) -> io::Result<()> {
        self.show_thinking = !self.show_thinking;
        self.taught_thinking = true;
        self.start_row()?;
        let note = if self.show_thinking {
            for thought in std::mem::take(&mut self.last_thoughts) {
                let header = Row::thought(Mark::Thought, "", "").draw(self.styled, Room::Whole);
                writeln!(self.out, "{header}")?;
                self.write_thought(&thought)?;
                self.end_line()?;
                self.last_thoughts.push(thought);
            }
            "thinking is shown in full; /thinking folds it"
        } else {
            "thinking is folded to one row; /thinking shows it"
        };
        let mut line = String::new();
        paint(&mut line, self.styled, colour::SUBTLE, note);
        writeln!(self.out, "{line}")?;
        self.out.flush()
    }

    fn complete_thought(&mut self, streamed: &str, text: &str) -> io::Result<()> {
        if self.show_thinking {
            if streamed.is_empty() && !text.trim().is_empty() {
                self.start_row()?;
                let header = Row::thought(Mark::Thought, "", "").draw(self.styled, Room::Whole);
                writeln!(self.out, "{header}")?;
            }
            self.write_thought(text.strip_prefix(streamed).unwrap_or(text))?;
            self.end_line()?;
        } else {
            let summary = thought_summary(text);
            if !summary.is_empty() {
                let hint = if self.taught_thinking {
                    ""
                } else {
                    "/thinking to expand"
                };
                self.taught_thinking = true;
                let line =
                    Row::thought(Mark::Thought, &summary, hint).draw(self.styled, self.room());
                self.write_line(&line)?;
            } else {
                // Only the spinner showed it.
                self.clear_status()?;
                self.draw_status()?;
            }
        }
        if !text.trim().is_empty() {
            self.turn.thoughts.push(text.to_owned());
        }
        Ok(())
    }

    /// A thought the next step ended without saying so.
    fn settle_thought(&mut self) -> io::Result<()> {
        match self.turn.thinking.take() {
            Some(streamed) => self.complete_thought(&streamed, &streamed),
            None => Ok(()),
        }
    }

    fn write_thought(&mut self, text: &str) -> io::Result<()> {
        let text = lines_only(text);
        if text.is_empty() {
            return Ok(());
        }
        if self.styled {
            write!(self.out, "{}{text}{}", colour::THOUGHT, colour::RESET)?;
        } else {
            self.out.write_all(text.as_bytes())?;
        }
        self.mid_line = !text.ends_with('\n');
        Ok(())
    }

    fn take_call(&mut self, id: &str) -> Option<Call> {
        let index = self.turn.calls.iter().position(|call| call.id == id)?;
        Some(self.turn.calls.remove(index))
    }

    /// The files a finished call changed: what a write named, and the
    /// targets of a coding task that merged.
    fn note_changes(&mut self, call: &Call, summary: &str) {
        let paths: Vec<&str> = match call.name.as_str() {
            "write_file" | "edit_file" => call
                .args
                .get("path")
                .and_then(Value::as_str)
                .into_iter()
                .collect(),
            "run_coding_task" if summary.starts_with("merged") => call
                .args
                .get("targets")
                .and_then(Value::as_array)
                .map(|targets| targets.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        self.turn.files.extend(paths.into_iter().map(str::to_owned));
    }

    fn room(&self) -> Room {
        Room::Fit(self.cells().unwrap_or(PIPED_ROW_CELLS))
    }

    /// The terminal's width less its last column, so a full row never wraps.
    fn cells(&self) -> Option<usize> {
        if !self.styled {
            return None;
        }
        self.width
            .or_else(|| {
                crossterm::terminal::size()
                    .ok()
                    .map(|(columns, _)| usize::from(columns))
            })
            .filter(|columns| *columns > 1)
            .map(|columns| columns - 1)
    }

    /// Write a whole line above the running row, which is then redrawn.
    fn write_line(&mut self, line: &str) -> io::Result<()> {
        self.start_row()?;
        writeln!(self.out, "{line}")?;
        self.draw_status()?;
        self.out.flush()
    }

    /// Clear the running row and end any unfinished line, so a row starts
    /// at the left edge.
    fn start_row(&mut self) -> io::Result<()> {
        self.clear_status()?;
        self.end_line()
    }

    fn end_line(&mut self) -> io::Result<()> {
        if self.mid_line {
            writeln!(self.out)?;
            self.mid_line = false;
        }
        Ok(())
    }

    fn clear_status(&mut self) -> io::Result<()> {
        if self.status {
            write!(self.out, "\r{ERASE_LINE}")?;
            self.status = false;
        }
        Ok(())
    }

    /// The running row: the newest running call, else a folded thought in
    /// progress. Only on a terminal, and only at the start of a line.
    fn draw_status(&mut self) -> io::Result<()> {
        if !self.styled || self.mid_line {
            return Ok(());
        }
        let Some(cells) = self.cells() else {
            return Ok(());
        };
        let mark = Mark::Spin(self.turn.frame);
        let line = if let Some(call) = self.turn.calls.last() {
            Row::tool(mark, &call.name, &call.arg, "").draw(true, Room::Strict(cells))
        } else if self.turn.thinking.is_some() && !self.show_thinking {
            Row::thought(mark, "", "").draw(true, Room::Strict(cells))
        } else {
            return Ok(());
        };
        write!(self.out, "\r{line}{ERASE_LINE}")?;
        self.status = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(view: &ChatView<Vec<u8>>) -> String {
        String::from_utf8(view.written().clone()).unwrap()
    }

    /// The demo's turn, piped: one plain row per step, in order.
    #[test]
    fn a_turn_prints_one_row_per_step_and_a_done_row() {
        let mut view = ChatView::plain(Vec::new());
        view.begin_turn(false);
        view.thought_delta("**Planning the change**\n\nacross 2 files")
            .unwrap();
        view.thought_completed("**Planning the change**\n\nacross 2 files")
            .unwrap();
        view.tool_call(
            "1",
            "grep_code",
            json!({"pattern": "fn send", "path_glob": "src/**/*.rs"}),
        )
        .unwrap();
        view.tool_success(
            "1",
            "src/a.rs:1: fn send\nsrc/b.rs:2: fn send\nsrc/c.rs:3: fn send\n",
        )
        .unwrap();
        view.tool_call(
            "2",
            "edit_file",
            json!({"path": "src/http/client.rs", "old_text": "a", "new_text": "b"}),
        )
        .unwrap();
        view.ask(
            "2",
            "",
            "src/http/client.rs\nold_text: a\nnew_text: b",
            "[y/N]",
        )
        .unwrap();
        view.answered("y\n").unwrap();
        view.tool_success("2", "edited src/http/client.rs (1 replacement at line 12)")
            .unwrap();
        view.tool_call("3", "bash", json!({"command": "cargo test --workspace"}))
            .unwrap();
        view.tool_success("3", "exit code: 101\nstdout:\ntest a ... FAILED\n")
            .unwrap();
        view.token("Done: the client retries.").unwrap();
        view.token_usage(18_400);
        view.done().unwrap();
        view.end_turn().unwrap();

        assert_eq!(
            text(&view),
            "◆ thinking Planning the change   /thinking to expand\n\
             ✓ grep_code \"fn send\" src/**/*.rs   3 matches\n\
             ? edit_file src/http/client.rs   allow? [y/N] y\n\
             ✓ edit_file src/http/client.rs   1 replacement at line 12\n\
             ✗ bash cargo test --workspace   exit 101 · 1 line\n\
             Done: the client retries.\n\
             \n\
             ● done · 1 file changed · 18.4k tokens\n"
        );
    }

    #[test]
    fn a_failed_call_shows_the_first_line_of_its_error() {
        let mut view = ChatView::plain(Vec::new());
        view.tool_call("1", "read_file", json!({"path": "nope.rs"}))
            .unwrap();
        view.tool_error("1", "read_file", "file not found: nope.rs\ncaused by ...")
            .unwrap();
        view.tool_error("9", "write_file", "").unwrap();

        assert_eq!(
            text(&view),
            "✗ read_file nope.rs   file not found: nope.rs\n✗ write_file   failed\n"
        );
    }

    /// A worker's progress is one line each: plain when piped, cut to the
    /// width on a terminal.
    #[test]
    fn delegated_progress_stays_one_line() {
        let thought = "worker thinking: **Plan**\n\nread the client first";
        let mut piped = ChatView::plain(Vec::new());
        piped.progress(thought).unwrap();
        let mut terminal = ChatView::on_terminal(Vec::new(), 24);
        terminal.progress(thought).unwrap();

        assert_eq!(
            text(&piped),
            "  … worker thinking: **Plan** read the client first\n"
        );
        assert_eq!(strip_colours(&text(&terminal)), "  … worker thinking: *…\n");
    }

    #[test]
    fn a_question_without_a_running_call_shows_what_it_asks_whole() {
        let mut view = ChatView::plain(Vec::new());
        view.ask(
            "merge_unverified-t1",
            "Merge a change that was not fully verified?",
            "Coding task t1 passed its build\nbut no tests ran.",
            "[y/N]",
        )
        .unwrap();
        view.answered("").unwrap();

        assert_eq!(
            text(&view),
            "? Merge a change that was not fully verified?\n\
             Coding task t1 passed its build\nbut no tests ran. [y/N] \n"
        );
    }

    /// A thought folds to one row until `/thinking`, which then shows the
    /// last turn's whole and later ones as they stream.
    #[test]
    fn thinking_folds_until_toggled_and_then_streams_whole() {
        let mut view = ChatView::plain(Vec::new());
        view.begin_turn(true);
        view.thought_completed("first line\nsecond line").unwrap();
        view.end_turn().unwrap();
        view.toggle_thinking().unwrap();
        view.begin_turn(true);
        view.thought_delta("now ").unwrap();
        view.thought_delta("in full").unwrap();
        view.thought_completed("now in full").unwrap();
        view.end_turn().unwrap();
        view.toggle_thinking().unwrap();

        assert_eq!(
            text(&view),
            "◆ thinking first line   /thinking to expand\n\
             ◆ thinking\nfirst line\nsecond line\n\
             thinking is shown in full; /thinking folds it\n\
             ◆ thinking\nnow in full\n\
             thinking is folded to one row; /thinking shows it\n"
        );
    }

    #[test]
    fn a_thought_the_next_step_ends_still_gets_its_row() {
        let mut view = ChatView::plain(Vec::new());
        view.thought_delta("checking the parser").unwrap();
        view.token("It parses.").unwrap();

        assert_eq!(
            text(&view),
            "◆ thinking checking the parser   /thinking to expand\nIt parses."
        );
    }

    /// On a terminal the running call is one row whose spinner turns in
    /// place, and its finished row replaces it.
    #[test]
    fn a_running_call_spins_in_place_and_is_replaced_by_its_result() {
        let mut view = ChatView::on_terminal(Vec::new(), 80);
        view.tool_call("1", "read_file", json!({"path": "src/lib.rs"}))
            .unwrap();
        assert!(view.spinning());
        view.spin().unwrap();
        view.note("  … worker reading").unwrap();
        view.tool_success("1", "a\nb\n").unwrap();
        assert!(!view.spinning(), "nothing left running");

        let plain = strip_colours(&text(&view));
        assert_eq!(
            plain,
            "\r⠋ read_file src/lib.rs\x1b[K\
             \r⠙ read_file src/lib.rs\x1b[K\
             \r\x1b[K  … worker reading\n\
             \r⠙ read_file src/lib.rs\x1b[K\
             \r\x1b[K✓ read_file src/lib.rs   2 lines\n"
        );
        assert!(
            text(&view).contains("\x1b[38;2;74;222;128m✓"),
            "green check"
        );
    }

    #[test]
    fn rows_fit_the_terminal_by_cell_width() {
        let wide = "あ".repeat(60);
        let mut view = ChatView::on_terminal(Vec::new(), 40);
        view.tool_call("1", "read_file", json!({"path": wide}))
            .unwrap();
        view.tool_success("1", "x\n").unwrap();

        let plain = strip_colours(&text(&view));
        let rows: Vec<&str> = plain
            .split(['\r', '\n'])
            .map(|row| row.trim_start_matches("\x1b[K").trim_end_matches("\x1b[K"))
            .filter(|row| !row.is_empty())
            .collect();
        assert_eq!(rows.len(), 2, "{rows:?}");
        for row in rows {
            assert!(row.width() <= 39, "{row:?} is {} cells", row.width());
            assert!(row.contains('…'), "{row:?}");
        }
    }

    #[test]
    fn a_turn_this_terminal_sent_tells_its_time_and_a_followed_one_does_not() {
        assert_eq!(done_text(0, 0, None), "done");
        assert_eq!(
            done_text(2, 830, Some(Duration::from_millis(41_234))),
            "done · 2 files changed · 830 tokens · 41.2s"
        );
    }

    #[test]
    fn tool_text_cannot_steer_the_terminal() {
        let mut view = ChatView::plain(Vec::new());
        view.tool_call("1", "bash", json!({"command": "echo \u{1b}[2Jhi\nthere"}))
            .unwrap();
        view.tool_success("1", "exit code: 0\nstdout:\nhi\n")
            .unwrap();

        assert_eq!(text(&view), "✓ bash echo [2Jhi there   1 line\n");
    }

    #[test]
    fn each_tool_names_what_it_works_on() {
        let cases = [
            (
                "bash",
                json!({"program": "cargo", "args": ["test", "-q"]}),
                "cargo test -q",
            ),
            ("grep_code", json!({"pattern": "fn x"}), "\"fn x\""),
            (
                "call_graph",
                json!({"symbol": "run", "direction": "callees"}),
                "run (callees)",
            ),
            (
                "run_coding_task",
                json!({"description": "add retry", "targets": ["a.rs", "b.rs"]}),
                "a.rs, b.rs",
            ),
            (
                "run_coding_task",
                json!({"description": "add retry"}),
                "add retry",
            ),
            (
                "web_fetch",
                json!({"url": "https://example.com"}),
                "{\"url\":\"https://example.com\"}",
            ),
            ("list_tasks", json!({}), ""),
            (
                "agent",
                json!({"kind": "change", "parts": [{"prompt": "p", "files": ["a.rs"]}, {"prompt": "q", "files": ["b.rs", "c.rs"]}]}),
                "a.rs | b.rs, c.rs",
            ),
            // As a live model sent `parts`: a string holding the list, its
            // backticks escaped as JSON does not allow (I-091 S4).
            (
                "agent",
                json!({"kind": "change", "parts": "[{\"prompt\":\"q \\`x\\`\",\"files\":[\"a.rs\"]},{\"prompt\":\"p\",\"files\":[\"b.rs\"]}]"}),
                "a.rs | b.rs",
            ),
        ];
        for (name, args, expected) in cases {
            assert_eq!(tool_argument(name, &args), expected, "{name}");
        }
    }

    fn strip_colours(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("\x1b[") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let end = after
                .find(|ch: char| ch.is_ascii_alphabetic())
                .unwrap_or(after.len());
            if after[end..].starts_with('m') {
                rest = &after[end + 1..];
            } else {
                // Not a colour: keep it, e.g. the erase-line sequence.
                out.push_str(&rest[start..start + 2 + end + 1]);
                rest = &after[end + 1..];
            }
        }
        out.push_str(rest);
        out
    }
}
