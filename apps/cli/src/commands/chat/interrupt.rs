//! Ctrl+C in a chat (I-101 N1): it stops the running turn, or the side
//! question waiting, and the chat goes on; at the `> ` prompt it ends the
//! chat. The TUI, the GUI, Claude Code, and opencode each stop a turn with
//! one key; this is `koteli-cli chat`'s.
//!
//! WHY a type: once this process catches Ctrl+C it catches it for good, so
//! each wait a press must end names it, and tests press it without sending
//! the process a signal.

use std::sync::Arc;

use koteli_core::chat::{KEPT_NOTE, STOPPED_REASON};
use tokio::sync::watch;

use crate::error::CliError;
use crate::gateway::ChatAgentGateway;

use super::render::AnswerInput;

/// Where a press comes from.
#[derive(Debug, Clone)]
pub(super) enum Interrupt {
    /// Ctrl+C at the terminal.
    CtrlC,
    /// A test's: each `notify_one` is one press.
    #[cfg(test)]
    Test(Arc<tokio::sync::Notify>),
}

impl Interrupt {
    /// Resolves at the next press.
    pub(super) async fn pressed(&self) {
        match self {
            Self::CtrlC => {
                // WHY wait for good on an error: a Ctrl+C this process cannot
                // catch keeps its default, which ends the process.
                if tokio::signal::ctrl_c().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            #[cfg(test)]
            Self::Test(press) => press.notified().await,
        }
    }
}

/// Whether a turn was asked to stop, shared with what waits on its prompts.
#[derive(Debug, Clone)]
pub(super) struct Stop(Arc<watch::Sender<bool>>);

impl Default for Stop {
    fn default() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }
}

impl Stop {
    pub(super) fn raise(&self) {
        self.0.send_replace(true);
    }

    pub(super) fn raised(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves once raised.
    async fn wait(&self) {
        let mut raised = self.0.subscribe();
        // WHY the error ignored: `self` holds the sender, so it cannot close.
        let _ = raised.wait_for(|raised| *raised).await;
    }
}

/// At the next press, raise `stop` and ask the daemon to stop the turn of
/// `conversation_id`; resolves once the daemon answered, which it does
/// after the turn stopped and kept what it changed (I-092, D33). The turn's
/// own end, which says what it kept, is what ends a turn.
///
/// WHY a caller finishes it once `stop` is raised, even after the turn
/// ended: `cancel_turn` is a request on the daemon's control connection,
/// and one dropped before its answer is read leaves that answer for the
/// next request, which then fails ("response ID mismatch", seen live).
pub(super) async fn stop_on_press(
    gateway: &impl ChatAgentGateway,
    conversation_id: &str,
    interrupt: &Interrupt,
    stop: &Stop,
) {
    interrupt.pressed().await;
    stop.raise();
    if let Err(error) = gateway.cancel_turn(conversation_id).await {
        eprintln!("\nNot stopped: {error}");
    }
}

/// A turn's prompts, answered until the turn stops; a prompt still waiting
/// then goes unanswered, for the daemon dropped it with the turn.
pub(super) struct StoppableAnswers<'a, A> {
    answers: &'a mut A,
    stop: Stop,
    unread: bool,
}

impl<'a, A> StoppableAnswers<'a, A> {
    pub(super) fn new(answers: &'a mut A, stop: Stop) -> Self {
        Self {
            answers,
            stop,
            unread: false,
        }
    }

    /// Whether the stop left a read of `answers` waiting: a terminal's line
    /// read, which cannot be called off, then still runs.
    pub(super) fn left_unread(&self) -> bool {
        self.unread
    }
}

#[async_trait::async_trait]
impl<A: AnswerInput> AnswerInput for StoppableAnswers<'_, A> {
    async fn read_answer(&mut self) -> std::io::Result<String> {
        if self.stop.raised() {
            return Ok(String::new());
        }
        let stop = self.stop.clone();
        tokio::select! {
            answer = self.answers.read_answer() => answer,
            () = stop.wait() => {
                self.unread = true;
                Ok(String::new())
            }
        }
    }

    fn stopped(&self) -> bool {
        self.stop.raised()
    }
}

/// How a stopped turn ended (I-092, D33): with a completed tool call the
/// daemon keeps its prompt and that work and says so after its reason
/// ([`KEPT_NOTE`]); with none it drops the turn from the conversation, as a
/// failed one. What a command the stop ended had changed stays on disk all
/// the same (ADR-0025 Decision 4), so the dropped line claims nothing about
/// files, and `/undo` still asks for the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stopped {
    Kept,
    Dropped,
}

impl Stopped {
    /// How `error` ended a stopped turn, by this client or another; `None`
    /// for any other failure. The TUI reads the same words
    /// (`is_interruption_message`).
    pub(super) fn of(error: &CliError) -> Option<Self> {
        let text = error.to_string();
        if !text.contains(STOPPED_REASON) && !text.contains("conversation interrupted") {
            return None;
        }
        Some(if text.contains(KEPT_NOTE) {
            Self::Kept
        } else {
            Self::Dropped
        })
    }

    /// What a chat shows for it.
    pub(super) fn line(self) -> String {
        match self {
            Self::Kept => format!("Stopped. {KEPT_NOTE}"),
            Self::Dropped => "Stopped. This turn is dropped from the conversation; send the \
                              message again to retry."
                .to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_core::chat::{KEPT_NOTE, STOPPED_REASON};

    use super::*;

    /// I-092 D33: a stopped turn the daemon kept says so after its reason,
    /// one it dropped does not, and any other failure is no stop; each kept
    /// or dropped turn gets the line that says which.
    #[test]
    fn a_stop_says_whether_the_turn_was_kept() {
        let kept = CliError::OperationFailed(format!("{STOPPED_REASON}: {KEPT_NOTE}"));
        let dropped = CliError::OperationFailed(STOPPED_REASON.to_owned());
        let failed = CliError::OperationFailed("provider error: 500".to_owned());

        assert_eq!(Stopped::of(&kept), Some(Stopped::Kept));
        assert_eq!(Stopped::of(&dropped), Some(Stopped::Dropped));
        assert_eq!(Stopped::of(&failed), None);
        assert_eq!(Stopped::Kept.line(), format!("Stopped. {KEPT_NOTE}"));
        assert_eq!(
            Stopped::Dropped.line(),
            "Stopped. This turn is dropped from the conversation; send the message again to retry."
        );
    }
}
