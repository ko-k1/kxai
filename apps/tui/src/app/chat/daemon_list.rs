//! The daemon's conversations in this TUI's session picker (ADR-0015
//! Decision 8): listed beside local sessions, marked while a prompt waits,
//! and opened into a local session the first time.

use super::*;
use crate::model::chat::daemon_list::{awaiting_by_id, daemon_only, merge_daemon_conversations};
use crate::model::chat::stored::StoredConversation;

pub(in crate::app) struct PendingDaemonList {
    rx: tokio::sync::oneshot::Receiver<
        Result<Option<Vec<koteli_protocol::ConversationSummary>>, String>,
    >,
    _task: OwnedTask,
}

pub(in crate::app) struct PendingDaemonOpen {
    id: Uuid,
    target: ChatOpenTarget,
    rx: tokio::sync::oneshot::Receiver<Result<Option<StoredConversation>, String>>,
    _task: OwnedTask,
}

impl App {
    /// The picker's list: local sessions and the conversations only the
    /// daemon has.
    pub(crate) fn picker_sessions(&self) -> Vec<crate::session::SessionInfo> {
        merge_daemon_conversations(
            &self.session.store.sessions,
            &self.chat.daemon_conversations,
        )
    }

    /// The prompt each listed conversation waits on, by id.
    pub(crate) fn picker_awaiting(&self) -> std::collections::HashMap<Uuid, String> {
        awaiting_by_id(&self.chat.daemon_conversations)
    }

    /// Ask the daemon for its conversations; the picker shows them when the
    /// answer arrives.
    pub(super) fn refresh_daemon_conversations(&mut self) {
        if self.chat.pending_daemon_list.is_some() {
            return;
        }
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::list_daemon_conversations(endpoint).await);
        });
        self.chat.pending_daemon_list = Some(PendingDaemonList {
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Open a conversation only the daemon has: read it, keep it as a local
    /// session under its id, then open that session as any other.
    pub(super) fn open_daemon_conversation(&mut self, id: Uuid, target: ChatOpenTarget) -> bool {
        if !daemon_only(
            &self.session.store.sessions,
            &self.chat.daemon_conversations,
            id,
        ) {
            return false;
        }
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot open it: the daemon is not connected.");
            return true;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ =
                tx.send(crate::daemon::read_stored_conversation(endpoint, id.to_string()).await);
        });
        self.chat.pending_daemon_open = Some(PendingDaemonOpen {
            id,
            target,
            rx,
            _task: OwnedTask::new(task),
        });
        self.notify_focused_chat("Opening the conversation from the daemon…");
        true
    }

    pub(crate) fn poll_daemon_conversations(&mut self) -> bool {
        let mut changed = false;
        if let Some(pending) = self.chat.pending_daemon_list.as_mut() {
            match pending.rx.try_recv() {
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    self.chat.pending_daemon_list = None;
                }
                Ok(result) => {
                    self.chat.pending_daemon_list = None;
                    match result {
                        Ok(Some(listed)) => {
                            self.chat.daemon_conversations = listed;
                            changed = true;
                        }
                        // An older daemon keeps none: the picker shows local
                        // sessions, as before.
                        Ok(None) => self.chat.daemon_conversations.clear(),
                        Err(error) => {
                            tracing::warn!(%error, "could not list the daemon's conversations");
                        }
                    }
                }
            }
        }
        let opened = match self
            .chat
            .pending_daemon_open
            .as_mut()
            .map(|p| p.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return changed,
            Some(result) => result,
        };
        let Some(pending) = self.chat.pending_daemon_open.take() else {
            return changed;
        };
        match opened {
            Ok(Ok(Some(stored))) => {
                self.adopt_daemon_conversation(pending.id, pending.target, stored)
            }
            Ok(Ok(None)) => {
                self.notify_focused_chat("The daemon no longer keeps that conversation.")
            }
            Ok(Err(error)) => self.notify_focused_chat(format!("Cannot open it: {error}")),
            Err(_) => {}
        }
        true
    }

    /// Keep `stored` as the local session `id`, then open it.
    ///
    /// WHY a local session: the TUI's tabs, footers, and retry staging are
    /// built on one; the next turn finds the daemon's copy the same and
    /// sends only what is new (I-045 S4a).
    fn adopt_daemon_conversation(
        &mut self,
        id: Uuid,
        target: ChatOpenTarget,
        stored: StoredConversation,
    ) {
        let mode = stored.unattended;
        let title = self
            .chat
            .daemon_conversations
            .iter()
            .find(|summary| Uuid::parse_str(&summary.conversation_id).ok() == Some(id))
            .and_then(|summary| summary.title.clone())
            .unwrap_or_default();
        let agent = self
            .chat_model()
            .map(|chat| chat.current_agent.name().to_string())
            .unwrap_or_else(|| "Build".into());
        let model = self
            .chat_model()
            .map(|chat| chat.model_name.clone())
            .unwrap_or_default();
        let created = self
            .session
            .store
            .try_create_session_with_id(id, &agent, &model, &title)
            .and_then(|_| {
                stored.messages.into_iter().try_for_each(|message| {
                    self.session
                        .store
                        .append_chat_message(id, message, &agent, &model, 0)
                })
            });
        if let Err(error) = created {
            self.notify_focused_chat(format!("Saving the conversation failed: {error}"));
            return;
        }
        match target {
            ChatOpenTarget::FocusedPane => self.switch_chat_session(id),
            ChatOpenTarget::SplitPane => self.switch_chat_session_in_split(id),
        }
        if let Some(chat) = self.chat_model_mut() {
            chat.unattended = mode;
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::frame as transport;
    use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    fn summary(id: Uuid) -> koteli_protocol::ConversationSummary {
        koteli_protocol::ConversationSummary {
            conversation_id: id.to_string(),
            title: Some("started in koteli-cli".into()),
            created_at: String::new(),
            updated_at: String::new(),
            message_count: 2,
            last_outcome: Some(koteli_protocol::ConversationOutcome::Completed),
            retry_available: false,
            unattended: None,
            size_bytes: 0,
            awaiting: Some("ask_human".into()),
        }
    }

    /// A fake daemon answering every request on one connection: the list,
    /// and the conversation it keeps.
    async fn serve(listener: TcpListener, id: Uuid) {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream, id));
        }
    }

    async fn answer(mut stream: TcpStream, id: Uuid) {
        loop {
            let Ok(Some(frame)) = transport::recv_frame(&mut stream).await else {
                return;
            };
            let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
            let answer = if request.method == RpcMethod::DaemonStatus.as_str() {
                serde_json::json!({"running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0})
            } else if request.method == RpcMethod::ConversationList.as_str() {
                serde_json::json!({"conversations": [summary(id)]})
            } else {
                assert_eq!(request.method, RpcMethod::ConversationGet.as_str());
                serde_json::to_value(koteli_protocol::ConversationGetResult {
                    summary: summary(id),
                    messages: vec![
                        koteli_protocol::ChatMessage::user("first"),
                        koteli_protocol::ChatMessage::assistant("one"),
                    ],
                    offset: 0,
                    failed_turn: None,
                })
                .unwrap()
            };
            transport::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, answer))
                .await
                .unwrap();
        }
    }

    async fn settle(app: &mut App) {
        for _ in 0..500 {
            if app.chat.pending_daemon_list.is_none() && app.chat.pending_daemon_open.is_none() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            app.poll_daemon_conversations();
        }
        panic!("the daemon's answer never arrived");
    }

    /// The picker lists a conversation another client started, and opening
    /// it keeps it as a local session under its id (ADR-0015, I-046 S1).
    #[tokio::test]
    async fn a_conversation_another_client_started_is_listed_and_opened() {
        let root = std::env::temp_dir().join(format!("koteli-daemon-list-{}", Uuid::now_v7()));
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        app.create_blank_chat_tab();
        let id = Uuid::now_v7();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let server = tokio::spawn(serve(listener, id));

        app.show_chat_session_picker(false);
        assert!(
            app.chat.pending_daemon_list.is_some(),
            "opening the picker asks the daemon"
        );
        settle(&mut app).await;

        let listed = app.picker_sessions();
        assert!(listed.iter().any(|session| session.id == id));
        assert_eq!(
            app.picker_awaiting().get(&id).map(String::as_str),
            Some("ask_human")
        );

        app.switch_chat_session(id);
        assert!(
            app.chat.pending_daemon_open.is_some(),
            "read from the daemon first"
        );
        settle(&mut app).await;

        let kept = SessionStore::new(&root).load_messages(id);
        assert_eq!(kept.len(), 2, "kept locally under its id");
        assert_eq!(kept[0].message.content, "first");
        let focused = app.chat.workspace.as_ref().unwrap().focused_tab().unwrap();
        assert_eq!(focused.session_id, Some(id));
        assert_eq!(focused.chat.messages.len(), 2);
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }
}
