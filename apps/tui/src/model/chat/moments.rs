//! What just changed in a chat that its pane marks with a short motion: a
//! row arriving, a call settling, the turn ending, a prompt opening, a
//! thought folding.
//!
//! WHY the model records them: only it tells a live change from the same
//! state read back from a stored session, which must not animate. The
//! motions themselves are frame state and live in the pane's `RenderState`;
//! the update layer turns each moment into one.

/// How a turn ended, for the mark its tab shows until it is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnMark {
    Completed,
    /// Failed or interrupted.
    Failed,
}

/// One live change a pane can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatMoment {
    /// The tool call at `entry` finished.
    CallSettled { entry: usize, succeeded: bool },
    /// The turn ended with its footer at `footer`.
    TurnEnded { footer: usize, mark: TurnMark },
    /// An approval prompt or a worker's question opened.
    PromptOpened,
    /// The thought at `entry` finished streaming and folded its body away.
    ThoughtFolded { entry: usize },
    /// A new row arrived at `entry`: a sent prompt, an answer, a thought,
    /// or a tool call.
    EntryArrived { entry: usize },
}

/// At most this many moments wait for the next frame; older ones go first.
///
/// WHY a bound: moments are drained on every poll, so only a stalled frame
/// loop lets them pile up, and a motion for a moment that old would only
/// replay what the screen already shows.
pub(crate) const MAX_MOMENTS: usize = 32;

/// Moments recorded since the update layer last took them, oldest first.
#[derive(Debug, Default)]
pub struct Moments(Vec<ChatMoment>);

impl Moments {
    pub(crate) fn record(&mut self, moment: ChatMoment) {
        if self.0.len() >= MAX_MOMENTS {
            self.0.remove(0);
        }
        self.0.push(moment);
    }

    /// Every moment recorded since the last take, oldest first.
    pub fn take(&mut self) -> Vec<ChatMoment> {
        std::mem::take(&mut self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_are_taken_once_in_order_and_bounded() {
        let mut moments = Moments::default();
        moments.record(ChatMoment::PromptOpened);
        moments.record(ChatMoment::ThoughtFolded { entry: 2 });
        assert_eq!(
            moments.take(),
            vec![
                ChatMoment::PromptOpened,
                ChatMoment::ThoughtFolded { entry: 2 }
            ]
        );
        assert!(moments.take().is_empty(), "taken once");

        for entry in 0..MAX_MOMENTS + 5 {
            moments.record(ChatMoment::CallSettled {
                entry,
                succeeded: true,
            });
        }
        let kept = moments.take();
        assert_eq!(kept.len(), MAX_MOMENTS);
        assert_eq!(
            kept[0],
            ChatMoment::CallSettled {
                entry: 5,
                succeeded: true
            },
            "the oldest went first"
        );
    }
}
