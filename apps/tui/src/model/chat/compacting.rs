//! A compaction of this chat while it runs: since when, and the message that
//! waits for it.

use std::time::{Duration, Instant};

use super::ChatModel;

#[derive(Debug)]
pub(super) struct Compacting {
    started_at: Instant,
    held_prompt: Option<String>,
}

impl ChatModel {
    /// A compaction has begun; `held_prompt` is sent when it ends.
    pub fn begin_compacting(&mut self, held_prompt: Option<String>) {
        self.compacting = Some(Compacting {
            started_at: Instant::now(),
            held_prompt,
        });
    }

    /// The running compaction now also holds `prompt` back.
    pub fn hold_while_compacting(&mut self, prompt: String) {
        if let Some(compacting) = &mut self.compacting {
            compacting.held_prompt = Some(prompt);
        }
    }

    /// The compaction has ended, whatever came of it.
    pub fn end_compacting(&mut self) {
        self.compacting = None;
    }

    /// How long a compaction has run; `None` when none does.
    pub fn compacting_for(&self) -> Option<Duration> {
        Some(self.compacting.as_ref()?.started_at.elapsed())
    }

    /// The message that is sent once the compaction has ended.
    pub fn held_prompt(&self) -> Option<&str> {
        self.compacting.as_ref()?.held_prompt.as_deref()
    }

    /// Whether a turn or a compaction runs, so that the chat is drawn anew
    /// for its clock.
    pub fn is_working(&self) -> bool {
        self.agent_busy || self.compacting.is_some()
    }
}
