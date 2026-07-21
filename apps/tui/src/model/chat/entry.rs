use ratatui::{layout::Rect, text::Line};
use std::time::{Duration, Instant};

use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};

pub struct ChatEntry {
    pub kind: ChatEntryKind,
    pub text: String,
    pub(crate) action: Option<ToolActionState>,
    pub render_key: Option<u64>,
    pub cached_lines: Vec<Line<'static>>,
    pub cached_width: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ToolToggleHitArea {
    pub entry_idx: usize,
    pub area: Rect,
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

#[derive(PartialEq)]
pub enum ChatEntryKind {
    UserMessage,
    AssistantToken,
    ToolCall,
    ToolSuccess,
    ToolError,
    ResponseFooter,
    Separator,
}
