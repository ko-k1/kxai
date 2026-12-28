//! Context compaction: starting, polling and applying compactor output.

use super::*;

impl App {
    pub fn compact_chat_session(&mut self) {
        self.start_chat_compaction(None, false);
    }

    pub fn set_chat_auto_compact(&mut self, setting: AutoCompactOverride) {
        if !(51..=95).contains(&setting.threshold) {
            return;
        }
        if let Some(chat) = self.chat_model_mut() {
            chat.auto_compact_override = Some(setting);
        }
        self.sync_chat_session();
        let session_id = match self.focused_session_id() {
            Some(session_id) => session_id,
            None => {
                let Some((agent, model, tab_id)) = self.chat.workspace.as_ref().map(|workspace| {
                    let tab = workspace.focused_tab().expect("focused chat tab");
                    (
                        tab.chat.current_agent.name().to_string(),
                        tab.chat.model_name.clone(),
                        tab.id,
                    )
                }) else {
                    return;
                };
                let session_id = self.session.store.create_session(&agent, &model);
                if let Some(tab) = self
                    .chat
                    .workspace
                    .as_mut()
                    .and_then(|workspace| workspace.tab_mut(tab_id))
                {
                    tab.session_id = Some(session_id);
                    tab.chat.bind_conversation(Some(session_id));
                    tab.shell_session_id = Some(session_id);
                }
                session_id
            }
        };
        let persistence_error = self
            .session
            .store
            .update_auto_compact_override(session_id, Some(setting))
            .err();
        if let Some(chat) = self.chat_model_mut() {
            if let Some(error) = persistence_error {
                chat.notify_error(format!("Saving the session failed: {error}"));
            } else {
                chat.notify_info(if setting.enabled {
                    format!("Auto-compaction enabled at {}%.", setting.threshold)
                } else {
                    "Auto-compaction disabled for this session.".into()
                });
            }
        }
        self.set_current_session_to_focused();
    }

    pub(super) fn start_chat_compaction(
        &mut self,
        queued_turn: Option<PreparedChatTurn>,
        automatic: bool,
    ) -> bool {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return false;
        };
        if self.chat.pending_compactions.contains_key(&tab_id) {
            return true;
        }
        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before compacting.");
            }
            return false;
        }

        self.sync_chat_session();
        let Some(session_id) = self.focused_session_id() else {
            return false;
        };
        let raw_message_count = match self.session.store.raw_message_count(session_id) {
            Ok(count) => count,
            Err(error) => {
                if let Some(chat) = self.chat_model_mut() {
                    chat.notify_warn(format!(
                        "Compaction stopped: reading the session failed: {error}"
                    ));
                }
                return false;
            }
        };
        let Some((
            messages,
            split,
            target,
            context_window,
            agent,
            model,
            before_tokens,
            base_usage,
            base_telemetry,
        )) = self.chat_model().and_then(|chat| {
            let messages = chat.messages.clone();
            // WHY two targets: `/compact` cuts to half the window as asked;
            // automatic compaction cuts to half its trigger so it is not due
            // again on the next turn.
            let target = if automatic {
                chat.auto_compaction_message_target()
            } else {
                chat.compaction_message_target()
            };
            let split = koteli_application::compaction::whole_turn_split(&messages, target)?;
            let before_tokens = koteli_application::compaction::estimate_messages_tokens(&messages);
            Some((
                messages,
                split,
                target,
                chat.context_window,
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
                before_tokens,
                chat.token_usage,
                chat.last_telemetry.clone(),
            ))
        })
        else {
            if !automatic && let Some(chat) = self.chat_model_mut() {
                chat.notify_info("Nothing to compact at the 50% target.");
            }
            return false;
        };

        let removed = messages[..split].to_vec();
        let kept = messages[split..].to_vec();
        let removed_for_task = removed.clone();
        let max_output_tokens =
            koteli_application::compaction::summary_output_limit(context_window);
        let backend =
            DaemonChatBackend::new(self.connection.chat_daemon_endpoint.clone(), "compactor");
        let endpoint = self.connection.chat_daemon_endpoint.current();
        let compact = koteli_protocol::SessionCompactParams {
            session_id: session_id.to_string(),
            target_tokens: target,
            context_window,
            expected_message_count: u64::try_from(messages.len()).ok(),
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task_handle = tokio::spawn(async move {
            // WHY the daemon first: it holds the copy every client shares
            // (ADR-0015, I-045 S4a); compacting only here would leave it
            // behind. Anything else (an older daemon, a copy it does not
            // hold or that differs) compacts here, as before.
            if let Some(endpoint) = endpoint
                && let Some(output) = compact_in_daemon(endpoint, compact).await
            {
                let _ = tx.send(output);
                return;
            }
            let removed_tokens =
                koteli_application::compaction::estimate_messages_tokens(&removed_for_task);
            let response = koteli_application::compaction::llm_extract::extract_session_summary(
                &removed_for_task,
                &backend,
                context_window,
            )
            .await;
            let (candidate, telemetry, token_usage, mut method, mut error) = match response {
                Ok(response) => (
                    response.content,
                    response.telemetry,
                    response.token_usage,
                    "llm".to_string(),
                    None,
                ),
                Err(reason) => (
                    String::new(),
                    None,
                    0,
                    "local_fallback".to_string(),
                    Some(reason.to_string()),
                ),
            };
            let summary =
                if koteli_application::compaction::accepts_summary(&candidate, removed_tokens) {
                    Some(candidate)
                } else {
                    method = "local_fallback".into();
                    let fallback = koteli_application::compaction::local_structured_summary(
                        &removed_for_task,
                        max_output_tokens,
                    );
                    if !koteli_application::compaction::accepts_summary(&fallback, removed_tokens) {
                        error = Some("compaction did not shrink the removed context".into());
                        None
                    } else {
                        Some(fallback)
                    }
                };
            let _ = tx.send(CompactorOutput {
                summary,
                error,
                telemetry,
                token_usage,
                method,
                daemon_split: None,
            });
        });

        let held_prompt = queued_turn.as_ref().map(|turn| turn.visible_prompt.clone());
        self.chat.pending_compactions.insert(
            tab_id,
            PendingCompaction {
                session_id,
                raw_message_count,
                removed,
                kept,
                agent,
                model,
                queued_turn,
                before_tokens,
                base_usage,
                base_telemetry,
                rx,
                _task: OwnedTask::new(task_handle),
            },
        );
        if let Some(chat) = self.chat_model_mut() {
            chat.begin_compacting(held_prompt);
        }
        true
    }

    pub fn poll_chat_compactions(&mut self) {
        let tab_ids: Vec<_> = self.chat.pending_compactions.keys().copied().collect();
        for tab_id in tab_ids {
            let result = match self.chat.pending_compactions.get_mut(&tab_id) {
                Some(pending) => match pending.rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty) => None,
                    Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                        Some(CompactorOutput {
                            summary: None,
                            error: Some("compactor task stopped unexpectedly".into()),
                            telemetry: None,
                            token_usage: 0,
                            method: "failed".into(),
                            daemon_split: None,
                        })
                    }
                },
                None => None,
            };
            let Some(result) = result else {
                continue;
            };
            let Some(pending) = self.chat.pending_compactions.remove(&tab_id) else {
                continue;
            };
            self.finish_chat_compaction(tab_id, pending, result);
        }
    }

    fn finish_chat_compaction(
        &mut self,
        tab_id: ChatTabId,
        pending: PendingCompaction,
        result: CompactorOutput,
    ) {
        let cumulative_usage = pending.base_usage.saturating_add(result.token_usage);
        let telemetry = result.telemetry.clone().or(pending.base_telemetry.clone());
        if let Some(chat) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .map(|tab| &mut tab.chat)
        {
            chat.end_compacting();
            chat.token_usage = cumulative_usage;
            if let Some(report) = result.telemetry.clone() {
                chat.last_telemetry = Some(report);
            }
        }

        let Some(summary) = result.summary else {
            let metadata_error =
                self.save_unstored_compaction(pending.session_id, cumulative_usage, telemetry);
            if let Some(chat) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(tab_id))
                .map(|tab| &mut tab.chat)
            {
                chat.notify_warn(result.error.unwrap_or_else(|| "Compaction failed.".into()));
                if let Some(error) = metadata_error {
                    chat.notify_error(format!("Saving the session failed: {error}"));
                }
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            return;
        };

        // WHY re-cut: the daemon cut its own copy; the same messages and
        // target give the same cut, but the tab follows the stored copy.
        let mut pending = pending;
        if let Some(split) = result.daemon_split
            && split != pending.removed.len()
        {
            let mut all = std::mem::take(&mut pending.removed);
            all.append(&mut pending.kept);
            let split = split.min(all.len());
            pending.kept = all.split_off(split);
            pending.removed = all;
        }
        let shortened = result.method == "local_fallback";
        let mut replacement = vec![ChatMessage::compacted(summary.clone())];
        replacement.extend(pending.kept.clone());
        let after_tokens = koteli_application::compaction::estimate_messages_tokens(&replacement);
        let record = CompactionRecord {
            timestamp: chrono::Utc::now(),
            removed_messages: pending.removed.len(),
            before_tokens: pending.before_tokens,
            after_tokens,
            method: result.method,
        };
        let persisted = self
            .session
            .store
            .persist_compaction(crate::session::CompactionWrite {
                session_id: pending.session_id,
                raw_message_count: pending.raw_message_count,
                removed: &pending.removed,
                replacement: &replacement,
                agent: &pending.agent,
                model: &pending.model,
                cumulative_token_usage: cumulative_usage,
                telemetry: telemetry.clone(),
                record,
            });
        let metadata_error = match &persisted {
            Ok(()) => None,
            Err(_) => self.save_unstored_compaction(
                pending.session_id,
                cumulative_usage,
                telemetry.clone(),
            ),
        };
        let chat = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .map(|tab| &mut tab.chat);
        match (persisted, chat) {
            (Ok(()), Some(chat)) => {
                chat.last_telemetry = telemetry;
                chat.apply_persisted_compaction(summary, pending.kept);
                if shortened {
                    chat.notify_warn(
                        "The model gave no summary, so only the start of each older message \
                         is kept.",
                    );
                }
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            (Ok(()), None) => {}
            (Err(error), Some(chat)) => {
                chat.notify_warn(format!("Compaction persistence failed: {error}"));
                if let Some(error) = metadata_error {
                    chat.notify_error(format!("Saving the session failed: {error}"));
                }
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            // WHY logged: the tab closed while the summary ran, so no one
            // is left to tell.
            (Err(error), None) => {
                let session_id = pending.session_id;
                tracing::warn!(%session_id, %error, "could not store a closed tab's compaction");
                if let Some(error) = metadata_error {
                    tracing::warn!(
                        %session_id,
                        %error,
                        "could not save a closed tab's compaction usage"
                    );
                }
            }
        }
    }

    /// Saves the tokens a compaction spent when its summary was not stored,
    /// so the session still counts them; the first failure, if any.
    fn save_unstored_compaction(
        &mut self,
        session_id: Uuid,
        usage: u64,
        telemetry: Option<koteli_shared::context::LlmCallTelemetry>,
    ) -> Option<std::io::Error> {
        let store = &mut self.session.store;
        let usage = store.update_token_usage(session_id, usage).err();
        let telemetry = store.update_telemetry(session_id, telemetry).err();
        usage.or(telemetry)
    }
}

/// Compact the stored conversation in the daemon; `None` when the TUI should
/// compact locally instead.
async fn compact_in_daemon(
    endpoint: koteli_protocol::DaemonEndpoint,
    params: koteli_protocol::SessionCompactParams,
) -> Option<CompactorOutput> {
    let mut client = koteli_client::DaemonClient::connect_endpoint(endpoint)
        .await
        .ok()?;
    match client.session_compact(params).await {
        Ok(result) => Some(CompactorOutput {
            summary: result.summary_text.filter(|_| result.removed_messages > 0),
            error: result.reason,
            telemetry: result.telemetry,
            token_usage: result.token_usage,
            method: result.method.unwrap_or_else(|| "failed".into()),
            daemon_split: usize::try_from(result.removed_messages)
                .ok()
                .filter(|split| *split > 0),
        }),
        Err(error) => {
            tracing::info!(%error, "the daemon did not compact; compacting locally");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::frame as transport;
    use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    async fn receive(stream: &mut TcpStream) -> RequestEnvelope {
        serde_json::from_value(transport::recv_frame(stream).await.unwrap().unwrap()).unwrap()
    }

    /// An app whose focused tab shows a stored session of three long turns.
    fn app_with_three_turns(root: &std::path::Path) -> App {
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(root);
        let session_id = app
            .session
            .store
            .try_create_session_with_title("Ask", "test", "question 0")
            .unwrap();
        let long = "the parser fails on an empty input line ".repeat(40);
        for n in 0..3 {
            for message in [
                ChatMessage::user(format!("question {n}: {long}")),
                ChatMessage::assistant(format!("answer {n}: {long}")),
            ] {
                app.session
                    .store
                    .append_chat_message(session_id, message, "Ask", "test", 0)
                    .unwrap();
            }
        }
        let (chat, _, _) = app.load_chat_session_model(session_id).unwrap();
        app.set_chat_model(chat);
        let workspace = app.chat.workspace.as_mut().unwrap();
        let tab_id = workspace.focused_tab_id();
        workspace.tab_mut(tab_id).unwrap().session_id = Some(session_id);
        app.session.store.current_id = Some(session_id);
        app
    }

    /// `/compact` compacts the daemon's stored copy, and the tab and its
    /// local session take the daemon's summary (ADR-0015, I-045 S4a).
    #[tokio::test]
    async fn compaction_follows_the_daemons_stored_copy() {
        let root = std::env::temp_dir().join(format!("koteli-compact-{}", Uuid::now_v7()));
        let mut app = app_with_three_turns(&root);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let status = receive(&mut stream).await;
            let answer = serde_json::json!({
                "running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0
            });
            transport::send_frame(&mut stream, &ResponseEnvelope::ok(status.id, answer))
                .await
                .unwrap();
            let request = receive(&mut stream).await;
            assert_eq!(request.method, RpcMethod::ConversationCompact.as_str());
            let compacted = serde_json::json!({
                "summary": {
                    "conversation_id": request.params["conversation_id"],
                    "created_at": "", "updated_at": "", "message_count": 5,
                    "retry_available": false, "size_bytes": 0
                },
                "removed_messages": 2,
                "summary_text": "daemon summary",
                "method": "llm",
                "token_usage": 7
            });
            transport::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, compacted))
                .await
                .unwrap();
            request.params
        });

        assert!(app.chat_model().unwrap().compacting_for().is_none());
        app.compact_chat_session();
        assert!(app.chat_model().unwrap().compacting_for().is_some());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !app.chat.pending_compactions.is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "compaction never finished"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            app.poll_chat_compactions();
        }
        let sent = tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .expect("the daemon was asked to compact")
            .unwrap();

        assert_eq!(sent["expected_message_count"], 6, "{sent}");
        let chat = app.chat_model().unwrap();
        assert!(chat.compacting_for().is_none(), "its row goes with it");
        assert_eq!(chat.messages[0].content, "daemon summary");
        assert_eq!(chat.messages.len(), 5);
        assert!(chat.messages[1].content.starts_with("question 1"));
        let session_id = app.session.store.current_id.unwrap();
        let reopened = SessionStore::new(&root).load_messages(session_id);
        assert_eq!(reopened[0].message.content, "daemon summary");
        assert_eq!(reopened.len(), 5);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A log that cannot be counted stops `/compact` before it starts:
    /// counted as empty, the compaction would be anchored at message 0.
    #[tokio::test]
    async fn an_unreadable_log_stops_compaction_instead_of_counting_zero() {
        let root = std::env::temp_dir().join(format!("koteli-compact-{}", Uuid::now_v7()));
        let mut app = app_with_three_turns(&root);
        let session_id = app.session.store.current_id.unwrap();
        let log = app
            .session
            .store
            .sessions_dir()
            .join(session_id.to_string())
            .join("messages.jsonl");
        let mut contents = b"not json\n".to_vec();
        contents.extend(std::fs::read(&log).unwrap());
        std::fs::write(&log, &contents).unwrap();

        assert!(app.session.store.raw_message_count(session_id).is_err());
        app.compact_chat_session();

        assert!(
            app.chat.pending_compactions.is_empty(),
            "no compaction started"
        );
        let chat = app.chat_model().unwrap();
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("reading the session failed")),
            "{:?}",
            chat.notifications
                .iter()
                .map(|notice| &notice.text)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            std::fs::read(&log).unwrap(),
            contents,
            "the log is untouched"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// T-521, live: for twelve minutes the window showed neither the message
    /// just sent nor that anything ran.
    #[tokio::test]
    async fn a_compaction_shows_the_message_it_holds_until_it_ends() {
        let root = tempfile::tempdir().unwrap();
        for stored in [false, true] {
            let mut app = app_with_three_turns(&root.path().join(stored.to_string()));
            let tab_id = app.chat_workspace().unwrap().focused_tab_id();
            let turn = PreparedChatTurn::text("and now the last step".into());

            assert!(app.start_chat_compaction(Some(turn), true));
            let chat = app.chat_model().unwrap();
            assert!(chat.is_working());
            assert_eq!(chat.held_prompt(), Some("and now the last step"));

            let pending = app.chat.pending_compactions.remove(&tab_id).unwrap();
            let summary = stored.then(|| "what was done".to_string());
            app.finish_chat_compaction(
                tab_id,
                pending,
                CompactorOutput {
                    summary,
                    error: None,
                    telemetry: None,
                    token_usage: 0,
                    method: "llm".into(),
                    daemon_split: None,
                },
            );
            let chat = app.chat_model().unwrap();
            assert!(chat.compacting_for().is_none(), "stored: {stored}");
            assert_eq!(chat.held_prompt(), None);
            assert_eq!(chat.queued_turn_prompt(), Some("and now the last step"));
        }
    }

    /// A compaction whose summary returned for a session that spent 40
    /// tokens before it and 2 on it.
    fn returned(
        session_id: Uuid,
        removed: Vec<ChatMessage>,
    ) -> (PendingCompaction, CompactorOutput) {
        let (_, rx) = tokio::sync::oneshot::channel();
        let pending = PendingCompaction {
            session_id,
            raw_message_count: 0,
            removed,
            kept: Vec::new(),
            agent: "Ask".into(),
            model: "test".into(),
            queued_turn: None,
            before_tokens: 0,
            base_usage: 40,
            base_telemetry: None,
            rx,
            _task: OwnedTask::new(tokio::spawn(async {})),
        };
        let result = CompactorOutput {
            summary: Some("summary".into()),
            error: None,
            telemetry: None,
            token_usage: 2,
            method: "llm".into(),
            daemon_split: None,
        };
        (pending, result)
    }

    /// T-506: without a model's summary most of the older text is gone, and
    /// "Conversation compacted." alone did not say so.
    #[tokio::test]
    async fn a_compaction_without_the_models_summary_says_so() {
        for (method, told) in [("llm", false), ("local_fallback", true)] {
            let root = std::env::temp_dir().join(format!("koteli-compact-{}", Uuid::now_v7()));
            let mut app = app_with_three_turns(&root);
            let session_id = app.session.store.current_id.unwrap();
            let tab_id = app.chat.workspace.as_ref().unwrap().focused_tab_id();
            let removed = app.chat_model().unwrap().messages[..2].to_vec();
            let (mut pending, mut result) = returned(session_id, removed);
            pending.raw_message_count = 6;
            result.method = method.into();
            app.chat_model_mut().unwrap().notifications.clear();
            app.finish_chat_compaction(tab_id, pending, result);

            let chat = app.chat_model().unwrap();
            let shown: Vec<_> = chat.notifications.iter().map(|n| n.text.as_str()).collect();
            assert!(shown.contains(&"Conversation compacted."), "{shown:?}");
            let said = shown.iter().any(|text| text.contains("gave no summary"));
            assert_eq!(said, told, "{method}: {shown:?}");
            let _ = std::fs::remove_dir_all(root);
        }
    }

    /// A summary that cannot be stored still counts its tokens, and when
    /// that save fails too the user is told, as when no summary returns.
    #[tokio::test]
    async fn an_unstored_compaction_saves_its_usage_or_says_it_could_not() {
        let root = std::env::temp_dir().join(format!("koteli-compact-{}", Uuid::now_v7()));
        let mut app = app_with_three_turns(&root);
        let session_id = app.session.store.current_id.unwrap();
        let tab_id = app.chat.workspace.as_ref().unwrap().focused_tab_id();
        let notices = |app: &App| -> Vec<String> {
            let chat = app.chat_model().unwrap();
            chat.notifications
                .iter()
                .map(|notice| notice.text.clone())
                .collect()
        };

        // An empty cut is refused, but its tokens are still saved.
        app.chat_model_mut().unwrap().notifications.clear();
        let (pending, result) = returned(session_id, Vec::new());
        app.finish_chat_compaction(tab_id, pending, result);
        let reopened = SessionStore::new(&root);
        let stored = reopened
            .sessions
            .iter()
            .find(|session| session.id == session_id);
        assert_eq!(stored.unwrap().token_usage, 42);
        let shown = notices(&app);
        assert_eq!(
            shown,
            ["Compaction persistence failed: cannot archive an empty compaction"]
        );

        // A session gone from the store keeps neither.
        app.chat_model_mut().unwrap().notifications.clear();
        let (pending, result) = returned(Uuid::now_v7(), vec![ChatMessage::user("gone")]);
        app.finish_chat_compaction(tab_id, pending, result);
        let shown = notices(&app);
        assert_eq!(
            shown,
            [
                "Compaction persistence failed: session not found",
                "Saving the session failed: session not found",
            ]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// What this thread logs while the guards `capture_logs` returns live.
    #[derive(Clone, Default)]
    struct Logged(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Logged {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn capture_logs() -> (Logged, tracing::subscriber::DefaultGuard, tracing::Dispatch) {
        let logged = Logged::default();
        let writer = logged.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);
        // WHY a second dispatcher: with one registered, a line's interest is
        // decided by the first thread to reach it, which may log nowhere and
        // cache "never" for the process (T-192).
        let peer = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        (logged, guard, peer)
    }

    /// With its tab closed no one can be told, so both failures are logged.
    #[tokio::test]
    async fn a_closed_tabs_unstored_compaction_is_logged() {
        let root = std::env::temp_dir().join(format!("koteli-compact-{}", Uuid::now_v7()));
        let mut app = app_with_three_turns(&root);
        let (logged, _guard, _peer) = capture_logs();

        let (pending, result) = returned(Uuid::now_v7(), vec![ChatMessage::user("gone")]);
        app.finish_chat_compaction(ChatTabId::MAX, pending, result);

        let logs = String::from_utf8_lossy(&logged.0.lock().unwrap()).into_owned();
        assert!(
            logs.contains("could not store a closed tab's compaction"),
            "{logs}"
        );
        assert!(
            logs.contains("could not save a closed tab's compaction usage"),
            "{logs}"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
