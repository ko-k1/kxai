//! What is typed into a resumed chat (`chat --resume`): messages at its
//! prompt, and lines while a turn runs.

use std::io;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc;

use crate::error::{CliError, CliResult};

use super::composer::{Composer, ComposerOutcome, SlashCommand, bracketed_paste, pasted_text};
use super::render::ForwardedLines;

/// Where a resumed chat reads what is typed.
///
/// INVARIANT: a wait can be dropped and asked again without losing what was
/// typed, for the chat waits for the daemon at the same time.
pub(super) trait Typed {
    /// Show the prompt.
    fn ask(&mut self) -> CliResult<()>;

    /// The next message, or `None` once the user leaves or the input ends.
    async fn message(&mut self) -> CliResult<Option<String>>;

    /// Make room for the rows of a turn another client started. What was
    /// typed so far is there again at the next [`Self::ask`].
    fn step_aside(&mut self) -> CliResult<()>;

    /// The next line typed while a turn runs, or `None` once the input ends.
    async fn line(&mut self) -> Option<String>;
}

/// `> ` lines, when stdin or stdout is piped: scripts and tests type whole
/// lines.
impl Typed for ForwardedLines {
    fn ask(&mut self) -> CliResult<()> {
        print!("\n> ");
        // WHY std's flush: `print!` buffers in std's stdout, which a tokio
        // flush leaves alone, so the prompt showed only after the next line
        // was typed.
        io::Write::flush(&mut io::stdout())?;
        Ok(())
    }

    async fn message(&mut self) -> CliResult<Option<String>> {
        Ok(self.0.recv().await)
    }

    fn step_aside(&mut self) -> CliResult<()> {
        Ok(())
    }

    async fn line(&mut self) -> Option<String> {
        self.0.recv().await
    }
}

/// How many events wait for a chat that is not reading: a paste is one.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// A terminal: a new chat's input box for messages, and the terminal's own
/// line editing while a turn runs, since the turn's rows scroll meanwhile.
///
/// WHY one reader for both: a line read cannot be called off when the turn
/// ends, and would take the first keys typed into the box. Read as events,
/// what is typed goes to whichever of the two is there.
pub(super) struct TerminalInput {
    events: mpsc::Receiver<io::Result<Event>>,
    composer: Composer,
    commands: Vec<SlashCommand>,
    /// What was read so far of a line typed while a turn runs.
    line: String,
    /// Whether this terminal was told to mark pastes, and is told to stop.
    marks_pastes: bool,
}

impl TerminalInput {
    pub(super) fn start(commands: Vec<SlashCommand>) -> CliResult<Self> {
        let (events, received) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        // WHY a detached OS thread: as for `forward_stdin`, it does not keep
        // the process alive.
        std::thread::spawn(move || {
            loop {
                let event = crossterm::event::read();
                let failed = event.is_err();
                if events.blocking_send(event).is_err() || failed {
                    break;
                }
            }
        });
        bracketed_paste(true)?;
        let mut input = Self::reading(received, commands);
        input.marks_pastes = true;
        Ok(input)
    }

    fn reading(events: mpsc::Receiver<io::Result<Event>>, commands: Vec<SlashCommand>) -> Self {
        Self {
            events,
            composer: Composer::default(),
            commands,
            line: String::new(),
            marks_pastes: false,
        }
    }
}

impl Typed for TerminalInput {
    fn ask(&mut self) -> CliResult<()> {
        println!();
        self.composer.add_to_draft(&std::mem::take(&mut self.line));
        self.composer.open(&self.commands)?;
        Ok(())
    }

    async fn message(&mut self) -> CliResult<Option<String>> {
        while let Some(event) = self.events.recv().await {
            let outcome = self.composer.take(event?, &self.commands)?;
            // WHY on again: closing the box turned it off, and a paste typed
            // while the turn runs must still arrive as one.
            if outcome.is_some() {
                bracketed_paste(true)?;
            }
            match outcome {
                None => {}
                Some(ComposerOutcome::Submit(message)) => return Ok(Some(message)),
                Some(ComposerOutcome::Exit) => return Ok(None),
            }
        }
        Err(CliError::internal(anyhow::anyhow!(
            "the terminal can no longer be read"
        )))
    }

    fn step_aside(&mut self) -> CliResult<()> {
        self.composer.step_aside()?;
        bracketed_paste(true)?;
        Ok(())
    }

    async fn line(&mut self) -> Option<String> {
        loop {
            match self.events.recv().await? {
                Ok(event) => {
                    if let Some(line) = add_to_line(&mut self.line, event) {
                        return Some(line);
                    }
                }
                Err(error) => {
                    eprintln!("\nthe terminal can no longer be read: {error}");
                    return None;
                }
            }
        }
    }
}

impl Drop for TerminalInput {
    fn drop(&mut self) {
        if !self.marks_pastes {
            return;
        }
        // WHY ignored: the chat is over, and what ended it is what is
        // reported; a terminal that takes no more output needs no restoring.
        let _ = self.composer.step_aside();
        let _ = bracketed_paste(false);
    }
}

/// Add what `event` typed to `line`; the whole line once Enter ends it.
///
/// The terminal edits and echoes the line itself and hands it over at Enter,
/// so no editing key arrives here.
fn add_to_line(line: &mut String, event: Event) -> Option<String> {
    match event {
        Event::Paste(text) => line.push_str(&pasted_text(&text)),
        Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
            KeyCode::Enter => return Some(std::mem::take(line)),
            KeyCode::Tab => line.push('\t'),
            KeyCode::Char(character)
                if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() =>
            {
                line.push(character);
            }
            _ => {}
        },
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyEvent;

    use super::*;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// T-496: a paste of several lines while a turn runs was a message a
    /// line. It is one, sent at Enter.
    #[tokio::test]
    async fn a_paste_while_a_turn_runs_is_one_line_at_enter() {
        let (events, received) = mpsc::channel(8);
        let mut input = TerminalInput::reading(received, Vec::new());
        for event in [
            key(KeyCode::Char('a')),
            key(KeyCode::Char(' ')),
            Event::Paste("one\r\ntwo\rthree".into()),
            Event::Resize(80, 24),
            key(KeyCode::Enter),
            key(KeyCode::Char('y')),
            key(KeyCode::Enter),
        ] {
            events.send(Ok(event)).await.unwrap();
        }

        assert_eq!(input.line().await.as_deref(), Some("a one\ntwo\nthree"));
        assert_eq!(input.line().await.as_deref(), Some("y"));
    }

    /// The chat drops the wait whenever the daemon has news, and the next
    /// one goes on with the line; an input that ended says so.
    #[tokio::test]
    async fn a_dropped_wait_keeps_the_line_and_a_lost_terminal_ends_it() {
        let (events, received) = mpsc::channel(8);
        let mut input = TerminalInput::reading(received, Vec::new());
        events.send(Ok(key(KeyCode::Char('g')))).await.unwrap();
        let waited = tokio::time::timeout(std::time::Duration::from_millis(20), input.line()).await;
        assert!(waited.is_err(), "no Enter yet");
        events.send(Ok(key(KeyCode::Char('o')))).await.unwrap();
        events.send(Ok(key(KeyCode::Enter))).await.unwrap();
        assert_eq!(input.line().await.as_deref(), Some("go"));

        events
            .send(Err(io::Error::other("the terminal closed")))
            .await
            .unwrap();
        assert_eq!(input.line().await, None);
        drop(events);
        assert!(input.message().await.is_err());
    }
}
