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
