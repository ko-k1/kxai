use std::time::{Duration, Instant};

use crate::model::thinking::{ThinkingAnimation, ThinkingPattern};

pub struct ChatEntry {
    pub kind: ChatEntryKind,
    pub text: String,
    pub(crate) action: Option<ToolActionState>,
}

pub(crate) enum ToolActionState {
    Running {
        id: String,
        started_at: Instant,
        animation: ThinkingAnimation,
        /// The newest output tail the daemon streamed, display-only.
        output: String,
        /// Every line the tool has written, including lines trimmed from
        /// `output`.
        total_lines: u64,
        /// Whether the live block shows its whole tail instead of the preview.
        expanded: bool,
        /// The call is an interactive `bash` waiting for the user to type a
        /// line into its terminal.
        interactive: bool,
        /// Time spent on the user's approval prompts that have closed.
        waited: Duration,
        /// When the open approval prompt for this call appeared.
        waiting_since: Option<Instant>,
    },
    Finished {
        duration: Option<Duration>,
        succeeded: bool,
        output: String,
        expanded: bool,
    },
}

impl ToolActionState {
    pub(crate) fn running(id: String) -> Self {
        Self::Running {
            id,
            started_at: Instant::now(),
            animation: ThinkingAnimation::new(ThinkingPattern::Spinner),
            output: String::new(),
            total_lines: 0,
            expanded: false,
            interactive: false,
            waited: Duration::ZERO,
            waiting_since: None,
        }
    }

    /// A running interactive `bash` call awaiting the user's answer.
    #[cfg(test)]
    pub(crate) fn running_interactive(id: String) -> Self {
        let mut action = Self::running(id);
        if let Self::Running {
            interactive: flag, ..
        } = &mut action
        {
            *flag = true;
        }
        action
    }
}

/// How long a call started at `started_at` has run, leaving out the time
/// it waited on the user's approval (I-082 F15).
pub(crate) fn running_elapsed(
    started_at: Instant,
    waited: Duration,
    waiting_since: Option<Instant>,
) -> Duration {
    let waiting = waiting_since.map_or(Duration::ZERO, |since| since.elapsed());
    started_at.elapsed().saturating_sub(waited + waiting)
}

/// A tool call's row text: `[name]`, then its arguments as pretty JSON.
///
/// INVARIANT: one format for a live call and a restored one. The turn log
/// stores this text and the view parses it back (`parse_tool_call_entry`),
/// so it never changes shape.
pub(crate) fn tool_call_entry_text(name: &str, args: &serde_json::Value) -> String {
    let args = serde_json::to_string_pretty(args).unwrap_or_default();
    format!("[{name}] {args}")
}

/// What opens each progress line a running call's entry text carries after
/// the call ([`tool_call_entry_text`]): a delegated task's or an agent's
/// step.
///
/// WHY it cannot open a line of the call: the call's arguments are JSON,
/// whose strings escape their line breaks.
pub(crate) const PROGRESS_MARK: &str = "\n  … ";

/// A tool call's entry text split into the call and the progress lines
/// after it, which start with [`PROGRESS_MARK`].
pub(crate) fn split_progress(text: &str) -> (&str, &str) {
    match text.find(PROGRESS_MARK) {
        Some(at) => text.split_at(at),
        None => (text, ""),
    }
}

/// File mutations keep their diff open once finished; other tools collapse to
/// their heading. `entry_text` is the tool call row text
/// ([`tool_call_entry_text`]).
pub(crate) fn tool_expanded_by_default(entry_text: &str) -> bool {
    entry_text.starts_with("[write_file]") || entry_text.starts_with("[edit_file]")
}

/// Milliseconds as persisted in session footers and turn logs.
pub(crate) fn duration_to_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug, PartialEq)]
pub enum ChatEntryKind {
    UserMessage,
    AssistantToken,
    Thought {
        duration: Option<Duration>,
        expanded: bool,
    },
    ToolCall,
    ToolSuccess,
    ToolError,
    ResponseFooter,
    Separator,
}
