//! What a tab adopts from the conversation the daemon stores (ADR-0015).
//!
//! WHY: a turn now outlives the TUI that started it. A TUI reopened after
//! the daemon dropped the turn's stream (15 minutes on, or after a restart)
//! finds the turn only in the daemon's stored conversation.

use koteli_core::tool::ChatMessage;
use koteli_protocol::ConversationOutcome;

/// A stored conversation, in the client's message form.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredConversation {
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) last_outcome: Option<ConversationOutcome>,
    /// The turn a retry replays, when the daemon offers one: its prompt
    /// messages, and whether replaying it is safe.
    pub(crate) retry: Option<(Vec<ChatMessage>, bool)>,
    /// The mode the conversation chose; absent, the daemon's default.
    pub(crate) unattended: Option<koteli_protocol::UnattendedMode>,
}

/// What a tab does with the stored conversation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StoredReconcile {
    /// The tab already shows it, or a running turn is the live
    /// observer's to follow.
    Nothing,
    /// The stored conversation continues the tab's: add `tail`, and stage
    /// `retry` when the daemon left a turn to replay.
    Adopt {
        tail: Vec<ChatMessage>,
        retry: Option<(Vec<ChatMessage>, bool)>,
    },
    /// The two copies disagree before the tab's end (a compaction, or an
    /// edit through another client); the tab keeps its own.
    Diverged,
}

/// Decide what the tab showing `local` adopts from `stored`.
///
/// `has_retry` is whether the tab already offers a retry; the daemon's is
/// then the same turn, and staging it again would offer it twice.
pub(crate) fn reconcile_stored(
    local: &[ChatMessage],
    has_retry: bool,
    stored: &StoredConversation,
) -> StoredReconcile {
    if stored.last_outcome == Some(ConversationOutcome::Running) {
        return StoredReconcile::Nothing;
    }
    let extends = stored.messages.len() >= local.len()
        && local
            .iter()
            .zip(&stored.messages)
            .all(|(shown, kept)| same_message(shown, kept));
    if !extends {
        return StoredReconcile::Diverged;
    }
    let tail = stored.messages[local.len()..].to_vec();
    let retry = match stored.last_outcome {
        Some(
            ConversationOutcome::Cancelled
            | ConversationOutcome::Interrupted
            | ConversationOutcome::Failed,
        ) if !has_retry => stored
            .retry
            .clone()
            .filter(|(prompt, _)| !prompt.is_empty()),
        _ => None,
    };
    if tail.is_empty() && retry.is_none() {
        return StoredReconcile::Nothing;
    }
    StoredReconcile::Adopt { tail, retry }
}

/// Whether two copies of a message are the same message.
///
/// WHY not `==`: the daemon's copy went through the wire form, which may
/// fill defaults (trust, provider state) the TUI's copy left unset.
fn same_message(shown: &ChatMessage, kept: &ChatMessage) -> bool {
    shown.role == kept.role
        && shown.content == kept.content
        && shown.tool_call_id == kept.tool_call_id
        && shown.tool_calls.len() == kept.tool_calls.len()
        && shown
            .tool_calls
            .iter()
            .zip(&kept.tool_calls)
            .all(|(a, b)| a.id == b.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(
        messages: Vec<ChatMessage>,
        last_outcome: Option<ConversationOutcome>,
        retry: Option<(Vec<ChatMessage>, bool)>,
    ) -> StoredConversation {
        StoredConversation {
            messages,
            last_outcome,
            retry,
            unattended: None,
        }
    }

    fn earlier() -> Vec<ChatMessage> {
        vec![ChatMessage::user("first"), ChatMessage::assistant("one")]
    }

    #[test]
    fn a_turn_that_finished_after_the_tui_quit_is_adopted() {
        let mut kept = earlier();
        kept.push(ChatMessage::user("second"));
        kept.push(ChatMessage::assistant("two"));

        let decided = reconcile_stored(
            &earlier(),
            false,
            &stored(kept, Some(ConversationOutcome::Completed), None),
        );

        assert_eq!(
            decided,
            StoredReconcile::Adopt {
                tail: vec![ChatMessage::user("second"), ChatMessage::assistant("two")],
                retry: None,
            }
        );
    }

    /// The table of outcomes: what each leaves the reopened tab.
    #[test]
    fn each_outcome_leaves_the_tab_what_it_can_use() {
        let prompt = vec![ChatMessage::user("again")];
        let replay = Some((prompt.clone(), true));
        let cases = [
            // A running turn is the live observer's.
            (
                Some(ConversationOutcome::Running),
                false,
                StoredReconcile::Nothing,
            ),
            // Nothing new and nothing to replay.
            (
                Some(ConversationOutcome::Completed),
                false,
                StoredReconcile::Nothing,
            ),
            (None, false, StoredReconcile::Nothing),
            // An interrupted, cancelled, or failed turn is offered once.
            (
                Some(ConversationOutcome::Interrupted),
                false,
                StoredReconcile::Adopt {
                    tail: Vec::new(),
                    retry: replay.clone(),
                },
            ),
            (
                Some(ConversationOutcome::Cancelled),
                false,
                StoredReconcile::Adopt {
                    tail: Vec::new(),
                    retry: replay.clone(),
                },
            ),
            (
                Some(ConversationOutcome::Failed),
                false,
                StoredReconcile::Adopt {
                    tail: Vec::new(),
                    retry: replay.clone(),
                },
            ),
            // The tab already offers it.
            (
                Some(ConversationOutcome::Interrupted),
                true,
                StoredReconcile::Nothing,
            ),
        ];
        for (outcome, has_retry, expected) in cases {
            let decided = reconcile_stored(
                &earlier(),
                has_retry,
                &stored(earlier(), outcome, replay.clone()),
            );
            assert_eq!(decided, expected, "{outcome:?} has_retry={has_retry}");
        }
    }

    #[test]
    fn copies_that_disagree_are_left_alone() {
        let compacted = vec![ChatMessage::user("summary of earlier")];
        let shorter = vec![ChatMessage::user("first")];

        for kept in [compacted, shorter] {
            assert_eq!(
                reconcile_stored(
                    &earlier(),
                    false,
                    &stored(kept, Some(ConversationOutcome::Completed), None)
                ),
                StoredReconcile::Diverged
            );
        }
    }

    #[test]
    fn wire_defaults_do_not_make_a_message_different() {
        let mut through_the_wire = earlier();
        through_the_wire[0].source = Some("user_request".into());
        through_the_wire.push(ChatMessage::assistant("more"));

        let decided = reconcile_stored(
            &earlier(),
            false,
            &stored(through_the_wire, Some(ConversationOutcome::Completed), None),
        );

        assert!(
            matches!(decided, StoredReconcile::Adopt { .. }),
            "{decided:?}"
        );
    }
}
