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
                chat.notify_error(format!("Session write failed: {error}"));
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
        let raw_message_count = self.session.store.raw_message_count(session_id);
        let Some((
            messages,
            split,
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
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task_handle = tokio::spawn(async move {
            let removed_tokens =
                koteli_application::compaction::estimate_messages_tokens(&removed_for_task);
            let response = koteli_application::compaction::llm_extract::extract_session_summary(
                &removed_for_task,
                &backend,
                max_output_tokens,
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
            });
        });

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
            chat.notify_info(if automatic {
                "Auto-compacting before the queued turn…"
            } else {
                "Compacting conversation…"
            });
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
            chat.token_usage = cumulative_usage;
            if let Some(report) = result.telemetry.clone() {
                chat.last_telemetry = Some(report);
            }
        }

        let Some(summary) = result.summary else {
            let metadata_error = self
                .session
                .store
                .update_token_usage(pending.session_id, cumulative_usage)
                .err()
                .or_else(|| {
                    self.session
                        .store
                        .update_telemetry(pending.session_id, telemetry)
                        .err()
                });
            if let Some(chat) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(tab_id))
                .map(|tab| &mut tab.chat)
            {
                chat.notify_warn(result.error.unwrap_or_else(|| "Compaction failed.".into()));
                if let Some(error) = metadata_error {
                    chat.notify_error(format!("Session write failed: {error}"));
                }
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            return;
        };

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
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            (Ok(()), None) => {}
            (Err(error), Some(chat)) => {
                let _ = self
                    .session
                    .store
                    .update_token_usage(pending.session_id, cumulative_usage);
                let _ = self
                    .session
                    .store
                    .update_telemetry(pending.session_id, telemetry);
                chat.notify_warn(format!("Compaction persistence failed: {error}"));
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            (Err(_), None) => {
                let _ = self
                    .session
                    .store
                    .update_token_usage(pending.session_id, cumulative_usage);
                let _ = self
                    .session
                    .store
                    .update_telemetry(pending.session_id, telemetry);
            }
        }
    }
}
