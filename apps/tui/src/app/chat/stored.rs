//! Catching a tab up with the conversation the daemon stores (ADR-0015).
//!
//! WHY: quitting the TUI leaves its turn running in the daemon. A TUI
//! reopened before the daemon drops the turn's stream follows it live
//! (`live.rs`); after that, the turn is only in the stored conversation.

use super::*;
use crate::model::chat::stored::{StoredConversation, StoredReconcile, reconcile_stored};

pub(in crate::app) struct PendingStoredRead {
    rx: tokio::sync::oneshot::Receiver<Result<Option<StoredConversation>, String>>,
    /// How many messages the tab held when the read began: a tab that
    /// changed since decides again on its next check instead.
    known_messages: usize,
    _task: OwnedTask,
}

impl App {
    /// Read the daemon's copy of a tab's conversation, once per tab.
    ///
    /// Called when the live observer found nothing to follow, so the two
    /// never add the same turn.
    pub(super) fn queue_stored_conversation_read(&mut self, tab_id: ChatTabId) {
        if !self.chat.stored_conversation_checked.insert(tab_id) {
            return;
        }
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            return;
        };
        let Some((conversation_id, known_messages)) =
            self.chat.workspace.as_ref().and_then(|workspace| {
                let tab = workspace.tab(tab_id)?;
                if tab.chat.agent_busy {
                    return None;
                }
                Some((
                    tab.chat.conversation_id()?.to_string(),
                    tab.chat.messages.len(),
                ))
            })
        else {
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let read = crate::daemon::read_stored_conversation(endpoint, conversation_id).await;
            let _ = tx.send(read);
        });
        self.chat.pending_stored_reads.insert(
            tab_id,
            PendingStoredRead {
                rx,
                known_messages,
                _task: OwnedTask::new(task),
            },
        );
    }

    /// Read again each tab showing a conversation in `noticed`: the daemon
    /// added a notice to it outside any turn (ADR-0017), which the tab adopts
    /// as the stored conversation's new tail.
    pub(crate) fn reread_noticed_conversations(&mut self, noticed: &[String]) {
        if noticed.is_empty() {
            return;
        }
        let tabs: Vec<ChatTabId> = self
            .chat
            .workspace
            .as_ref()
            .map(|workspace| {
                workspace
                    .tabs()
                    .iter()
                    .filter(|tab| {
                        tab.chat.conversation_id().is_some_and(|id| {
                            let id = id.to_string();
                            noticed.contains(&id)
                        })
                    })
                    .map(|tab| tab.id)
                    .collect()
            })
            .unwrap_or_default();
        for tab_id in tabs {
            // WHY forget the check: a tab reads the daemon's copy once, on
            // open; a notice is a new reason to read it again.
            self.chat.stored_conversation_checked.remove(&tab_id);
            self.queue_stored_conversation_read(tab_id);
        }
    }

    pub(crate) fn poll_stored_conversation_reads(&mut self) -> bool {
        let tab_ids: Vec<_> = self.chat.pending_stored_reads.keys().copied().collect();
        let mut changed = false;
        for tab_id in tab_ids {
            let Some(pending) = self.chat.pending_stored_reads.get_mut(&tab_id) else {
                continue;
            };
            let read = match pending.rx.try_recv() {
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => continue,
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    self.chat.pending_stored_reads.remove(&tab_id);
                    continue;
                }
                Ok(read) => read,
            };
            let known = pending.known_messages;
            self.chat.pending_stored_reads.remove(&tab_id);
            changed |= match read {
                Ok(Some(stored)) => self.adopt_stored_conversation(tab_id, known, &stored),
                Ok(None) => false,
                Err(error) => {
                    // WHY a log, not a notice: the tab works without the
                    // daemon's copy, and an unreachable daemon is already
                    // shown in the status bar.
                    tracing::warn!(%error, "could not read the stored conversation");
                    false
                }
            };
        }
        changed
    }

    /// Bring the tab up to the daemon's copy, when it continues the tab's.
    ///
    /// The tail is appended to the local session and the tab rebuilt from
    /// it, exactly as reopening the session would show it.
    fn adopt_stored_conversation(
        &mut self,
        tab_id: ChatTabId,
        known_messages: usize,
        stored: &StoredConversation,
    ) -> bool {
        let Some(tab) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
        else {
            return false;
        };
        if tab.chat.agent_busy || tab.chat.messages.len() != known_messages {
            return false;
        }
        // WHY before reconciling: the mode is the daemon's whatever the
        // messages say, and another client may have switched it.
        let mode_changed = tab.chat.unattended != stored.unattended;
        tab.chat.unattended = stored.unattended;
        let Some(session_id) = tab.session_id else {
            return false;
        };
        let has_retry = tab.chat.offers_retry();
        let pending_mode = tab.chat.unattended_next;
        let (tail, retry) = match reconcile_stored(&tab.chat.messages, has_retry, stored) {
            StoredReconcile::Nothing => return mode_changed,
            StoredReconcile::Diverged => {
                tab.chat.notify_warn(
                    "The daemon's copy of this conversation differs from this TUI's; \
                     showing this TUI's.",
                );
                return true;
            }
            StoredReconcile::Adopt { tail, retry } => (tail, retry),
        };
        let agent = tab.chat.current_agent.name().to_string();
        let model = tab.chat.model_name.clone();
        let token_usage = tab.chat.token_usage;
        let adopted = tail.len();
        let adopted_only_notices = tail
            .iter()
            .all(|message| message.source.as_deref() == Some(koteli_protocol::TASK_NOTICE_SOURCE));
        let mut write_error = None;
        for message in tail {
            if let Err(error) = self.session.store.append_chat_message(
                session_id,
                message,
                &agent,
                &model,
                token_usage,
            ) {
                write_error = Some(error.to_string());
                break;
            }
        }
        if write_error.is_none()
            && let Some((prompt, allowed)) = &retry
            && let Err(error) =
                self.session
                    .store
                    .write_pending_retry(session_id, Some(prompt), *allowed)
        {
            write_error = Some(error.to_string());
        }
        if let Some(error) = write_error {
            self.notify_focused_chat(format!("Saving the conversation failed: {error}"));
            return true;
        }
        let Some((mut chat, _, _)) = self.load_chat_session_model(session_id) else {
            return false;
        };
        if adopted > 0 && !adopted_only_notices {
            chat.notify_info("Caught up with a turn that ran in the daemon after this TUI quit.");
        }
        if let Some(tab) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
        {
            chat.unattended = stored.unattended;
            chat.unattended_next = pending_mode;
            tab.chat = chat;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use koteli_core::tool::ChatMessage;
    use koteli_protocol::ConversationOutcome;

    use super::*;

    /// An app whose focused tab shows a stored session of `first` / `one`.
    fn app_with_session(root: &std::path::Path) -> (App, ChatTabId, uuid::Uuid) {
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(root);
        let session_id = app
            .session
            .store
            .try_create_session_with_title("Ask", "test", "first")
            .unwrap();
        for message in [ChatMessage::user("first"), ChatMessage::assistant("one")] {
            app.session
                .store
                .append_chat_message(session_id, message, "Ask", "test", 0)
                .unwrap();
        }
        let (chat, _, _) = app.load_chat_session_model(session_id).unwrap();
        app.set_chat_model(chat);
        let tab_id = app.chat.workspace.as_ref().unwrap().focused_tab_id();
        app.chat
            .workspace
            .as_mut()
            .unwrap()
            .tab_mut(tab_id)
            .unwrap()
            .session_id = Some(session_id);
        (app, tab_id, session_id)
    }

    fn tab_contents(app: &App, tab_id: ChatTabId) -> Vec<String> {
        let tab = app.chat.workspace.as_ref().unwrap().tab(tab_id).unwrap();
        tab.chat
            .messages
            .iter()
            .map(|m| m.content.clone())
            .collect()
    }

    #[test]
    fn a_turn_that_ran_after_the_quit_reaches_the_tab_and_its_session() {
        let root = std::env::temp_dir().join(format!("koteli-adopt-{}", uuid::Uuid::now_v7()));
        let (mut app, tab_id, session_id) = app_with_session(&root);
        let stored = StoredConversation {
            messages: vec![
                ChatMessage::user("first"),
                ChatMessage::assistant("one"),
                ChatMessage::user("second"),
                ChatMessage::assistant("two"),
            ],
            last_outcome: Some(ConversationOutcome::Completed),
            retry: None,
            unattended: None,
        };

        assert!(app.adopt_stored_conversation(tab_id, 2, &stored));

        assert_eq!(
            tab_contents(&app, tab_id),
            ["first", "one", "second", "two"]
        );
        let reopened = SessionStore::new(&root).load_messages(session_id);
        assert_eq!(reopened.len(), 4, "the local session keeps the turn too");
        // A tab that changed since the read began decides again later.
        assert!(!app.adopt_stored_conversation(tab_id, 2, &stored));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The daemon's mode reaches the tab with the read, even when the
    /// messages already match.
    #[test]
    fn the_stored_unattended_mode_reaches_the_tab() {
        let root = std::env::temp_dir().join(format!("koteli-adopt-{}", uuid::Uuid::now_v7()));
        let (mut app, tab_id, _) = app_with_session(&root);
        let stored = StoredConversation {
            messages: vec![ChatMessage::user("first"), ChatMessage::assistant("one")],
            last_outcome: Some(ConversationOutcome::Completed),
            retry: None,
            unattended: Some(koteli_protocol::UnattendedMode::Automate),
        };

        assert!(app.adopt_stored_conversation(tab_id, 2, &stored));
        assert!(
            !app.adopt_stored_conversation(tab_id, 2, &stored),
            "unchanged"
        );

        let tab = app.chat.workspace.as_ref().unwrap().tab(tab_id).unwrap();
        assert_eq!(
            tab.chat.unattended,
            Some(koteli_protocol::UnattendedMode::Automate)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_interrupted_turn_is_offered_as_a_retry_once() {
        let root = std::env::temp_dir().join(format!("koteli-adopt-{}", uuid::Uuid::now_v7()));
        let (mut app, tab_id, session_id) = app_with_session(&root);
        let stored = StoredConversation {
            messages: vec![ChatMessage::user("first"), ChatMessage::assistant("one")],
            last_outcome: Some(ConversationOutcome::Interrupted),
            retry: Some((vec![ChatMessage::user("long job")], true)),
            unattended: None,
        };

        assert!(app.adopt_stored_conversation(tab_id, 2, &stored));

        let tab = app.chat.workspace.as_ref().unwrap().tab(tab_id).unwrap();
        assert!(tab.chat.offers_retry());
        let staged = SessionStore::new(&root)
            .load_pending_retry(session_id)
            .unwrap();
        assert_eq!(staged.messages[0].content, "long job");
        // Already offered: the same read adds nothing a second time.
        assert!(!app.adopt_stored_conversation(tab_id, 2, &stored));
        let _ = std::fs::remove_dir_all(root);
    }
}
