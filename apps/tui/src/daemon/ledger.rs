use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Daemon chat sessions this TUI process has already accounted for, keyed
/// by persisted conversation id.
///
/// WHY: every chat turn runs as daemon sessions bound to the conversation
/// id, and the live monitor re-resolves that id to follow turns started by
/// *other* TUIs. Without this record a tab re-attached to the dead session
/// of its own just-ended turn (interrupt, error) and replayed it: a second
/// footer for one turn, the transcript rebuilt from the daemon's view, or a
/// spinner stuck waiting for a tool-loop continuation that never comes.
///
/// Only the newest session per conversation matters: `resolve` only ever
/// reports the newest, and a session started by another client is newer.
#[derive(Debug, Clone, Default)]
pub struct ChatSessionLedger {
    newest: Arc<Mutex<HashMap<String, String>>>,
}

impl ChatSessionLedger {
    /// Record that this process started or followed `session_id`; its
    /// outcome is (or will be) rendered by the turn that owns it.
    pub(crate) fn record(&self, conversation_id: &str, session_id: &str) {
        self.newest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(conversation_id.to_owned(), session_id.to_owned());
    }

    /// Whether `session_id` is the newest session this process accounted
    /// for in the conversation, so observing it could only replay it.
    pub(crate) fn is_accounted(&self, conversation_id: &str, session_id: &str) -> bool {
        self.newest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(conversation_id)
            .is_some_and(|newest| newest == session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_recorded_session_is_accounted() {
        let ledger = ChatSessionLedger::default();
        assert!(!ledger.is_accounted("conversation", "s1"));

        ledger.record("conversation", "s1");
        assert!(ledger.is_accounted("conversation", "s1"));
        assert!(!ledger.is_accounted("other", "s1"));

        // Clones share one record: backends and the monitor see the same.
        ledger.clone().record("conversation", "s2");
        assert!(!ledger.is_accounted("conversation", "s1"));
        assert!(ledger.is_accounted("conversation", "s2"));
    }
}
