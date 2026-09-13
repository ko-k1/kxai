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
            animation: ThinkingAnimation::new(ThinkingPattern::ToneCycle),
        }
    }
}

/// File mutations keep their diff open once finished; other tools collapse to
/// their heading. `entry_text` is the tool call row text (`[name] args`).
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
