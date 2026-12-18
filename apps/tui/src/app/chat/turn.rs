//! Preparing and dispatching a chat turn, including @-mention candidates.

use super::*;
use crate::model::chat::AutoCompaction;
use koteli_protocol::wording::undo;

impl App {
    pub(in crate::app) fn mention_project_root(&self) -> std::path::PathBuf {
        resolve_project_root(Path::new(&self.session.current_dir))
    }

    pub fn refresh_chat_mention_candidates(&mut self) {
        let candidates = ProjectContext::new(self.mention_project_root()).mention_candidates();
        if let Some(chat) = self.chat_model_mut()
            && chat.mention_picker_active()
        {
            chat.set_mention_candidates(candidates);
        }
    }

    pub fn prepare_chat_turn(&self, input: String, mentions: &[InputMention]) -> PreparedChatTurn {
        ProjectContext::new(self.mention_project_root()).prepare_turn(input, mentions)
    }

    pub fn send_prepared_chat_turn(&mut self, turn: PreparedChatTurn) {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return;
        };
        // The shown tab can always start a compaction, so it never waits.
        let _ = self.send_prepared_chat_turn_in(tab_id, turn, false);
    }

    /// Send the oldest queued message of every tab whose turn has ended:
    /// one per turn, prepared as Enter prepares it, and through the same
    /// path. Returns whether any was sent.
    ///
    /// WHY a tab waits while compacting or disconnected: the compaction
    /// sends its own held turn first, and a send would fail and lose the
    /// message.
    pub fn send_queued_messages(&mut self) -> bool {
        if !self.connection.connected {
            return false;
        }
        let Some(workspace) = self.chat.workspace.as_ref() else {
            return false;
        };
        let shown = workspace.focused_tab_id();
        // WHY skipped until shown: preparing reads every mentioned file, too
        // much to redo each frame only to wait again.
        let ready: Vec<ChatTabId> = workspace
            .tabs()
            .iter()
            .filter(|tab| {
                let chat = &tab.chat;
                !chat.agent_busy
                    && !chat.has_queued_turn()
                    && !chat.queued_messages().is_empty()
                    && !self.chat.pending_compactions.contains_key(&tab.id)
                    && (tab.id == shown || !self.chat.queue_waits_for_view.contains(&tab.id))
            })
            .map(|tab| tab.id)
            .collect();
        let mut sent = false;
        for tab_id in ready {
            let Some(message) = self
                .tab_chat_mut(tab_id)
                .and_then(ChatModel::take_next_queued)
            else {
                continue;
            };
            let turn = self.prepare_chat_turn(message.input.trim().to_string(), &message.mentions);
            match self.send_prepared_chat_turn_in(tab_id, turn, true) {
                Ok(()) => {
                    self.chat.queue_waits_for_view.remove(&tab_id);
                    sent = true;
                }
                Err(_) => {
                    self.chat.queue_waits_for_view.insert(tab_id);
                    if let Some(chat) = self.tab_chat_mut(tab_id) {
                        chat.requeue_next(message);
                    }
                }
            }
        }
        sent
    }

    /// Whether the shown tab is compacting, which holds its next turn.
    pub fn focused_chat_is_compacting(&self) -> bool {
        self.chat.workspace.as_ref().is_some_and(|workspace| {
            self.chat
                .pending_compactions
                .contains_key(&workspace.focused_tab_id())
        })
    }

    fn tab_chat(&self, tab_id: ChatTabId) -> Option<&ChatModel> {
        self.chat
            .workspace
            .as_ref()?
            .tab(tab_id)
            .map(|tab| &tab.chat)
    }

    fn tab_chat_mut(&mut self, tab_id: ChatTabId) -> Option<&mut ChatModel> {
        self.chat
            .workspace
            .as_mut()?
            .tab_mut(tab_id)
            .map(|tab| &mut tab.chat)
    }

    /// Send `turn` as `tab_id`'s next turn, or give it back when it must
    /// wait: an automatic compaction due first starts only in the shown
    /// tab. `keep_draft` leaves the composer as it is, for a queued message
    /// sent while a new one is being typed.
    fn send_prepared_chat_turn_in(
        &mut self,
        tab_id: ChatTabId,
        mut turn: PreparedChatTurn,
        keep_draft: bool,
    ) -> Result<(), PreparedChatTurn> {
        let shown = self
            .chat
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.focused_tab_id() == tab_id);
        if let Some(pending) = self.chat.pending_compactions.get_mut(&tab_id) {
            if pending.queued_turn.is_none() {
                pending.queued_turn = Some(turn);
            }
            if let Some(chat) = self.tab_chat_mut(tab_id) {
                chat.notify_info("Queued until compaction finishes.");
            }
            return Ok(());
        }

        let plan = self
            .tab_chat(tab_id)
            .map_or(AutoCompaction::NotDue, |chat| {
                chat.auto_compaction_for(&turn.messages)
            });
        match plan {
            AutoCompaction::Compact { .. } => {
                if !shown {
                    return Err(turn);
                }
                if self.start_chat_compaction(Some(turn.clone()), true) {
                    return Ok(());
                }
            }
            AutoCompaction::Unhelpful {
                fixed_tokens,
                window,
            } => {
                if let Some(chat) = self.tab_chat_mut(tab_id) {
                    chat.warn_unhelpful_auto_compaction(fixed_tokens, window);
                }
            }
            AutoCompaction::NotDue | AutoCompaction::NothingToCut => {}
        }
        // WHY before sending: the session's first turn is the one with no
        // message yet (ADR-0023 decision 5).
        let first_turn = self
            .tab_chat(tab_id)
            .is_some_and(|chat| chat.messages.is_empty());
        let sent = if let Some(chat) = self.tab_chat_mut(tab_id) {
            chat.fit_prepared_turn(&mut turn);
            if keep_draft {
                chat.send_prepared_keeping_draft(turn)
            } else {
                chat.send_prepared(turn)
            }
        } else {
            false
        };
        if sent {
            self.sync_chat_session();
            if first_turn {
                self.request_first_turn_mcp();
            }
        }
        Ok(())
    }

    /// `/undo`: take back the focused tab's last turn. The daemon restores
    /// its files first; only then does the turn leave history, so a refused
    /// undo changes nothing.
    pub fn undo_chat_turn(&mut self) {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return;
        };
        if self.chat.pending_undos.contains_key(&tab_id)
            || self.chat.pending_compactions.contains_key(&tab_id)
        {
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Wait for the running undo or compaction to finish.");
            }
            return;
        }
        self.sync_chat_session();
        let plan = match self.chat_model().map(ChatModel::undo_plan) {
            Some(Ok(plan)) => plan,
            Some(Err(reason)) => {
                if let Some(chat) = self.chat_model_mut() {
                    chat.notify_warn(reason);
                }
                return;
            }
            None => return,
        };
        if plan.session_ids.is_empty() {
            self.finish_chat_undo(tab_id, plan.prompt_index, Ok(None));
            return;
        }
        let conversation_id = self
            .chat_model()
            .and_then(|chat| chat.conversation_id().map(str::to_owned));
        let endpoint = self.connection.chat_daemon_endpoint.current();
        let remote = self.connection.remote.clone();
        let (Some(conversation_id), Some(endpoint)) = (conversation_id, endpoint) else {
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn(format!(
                    "{}; nothing was undone.",
                    koteli_protocol::NOT_CONNECTED
                ));
            }
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ =
                tx.send(undo_in_daemon(endpoint, remote, conversation_id, plan.session_ids).await);
        });
        self.chat.pending_undos.insert(
            tab_id,
            PendingUndo {
                prompt_index: plan.prompt_index,
                rx,
                _task: OwnedTask::new(task),
            },
        );
        if let Some(chat) = self.chat_model_mut() {
            chat.notify_info("Undoing the last turn…");
        }
    }

    pub fn poll_chat_undos(&mut self) {
        let tab_ids: Vec<_> = self.chat.pending_undos.keys().copied().collect();
        for tab_id in tab_ids {
            let reply = match self.chat.pending_undos.get_mut(&tab_id) {
                Some(pending) => match pending.rx.try_recv() {
                    Ok(reply) => reply,
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty) => continue,
                    Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                        Err("the undo stopped unexpectedly; nothing was undone".into())
                    }
                },
                None => continue,
            };
            if let Some(pending) = self.chat.pending_undos.remove(&tab_id) {
                self.finish_chat_undo(tab_id, pending.prompt_index, reply);
            }
        }
    }

    fn finish_chat_undo(&mut self, tab_id: ChatTabId, prompt_index: usize, reply: UndoReply) {
        let Some(tab) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
        else {
            return;
        };
        let undone = match reply {
            Ok(undone) => undone,
            Err(reason) => {
                tab.chat.notify_warn(reason);
                return;
            }
        };
        let session_id = tab.session_id;
        let chat = &tab.chat;
        let messages = chat.messages.clone();
        let agent = chat.current_agent.name().to_string();
        let model = chat.model_name.clone();
        let usage = chat.token_usage;
        let telemetry = chat.last_telemetry.clone();
        let persisted = match session_id {
            Some(session_id) => self.session.store.persist_undo(
                session_id,
                &messages,
                prompt_index,
                &agent,
                &model,
                usage,
                telemetry,
            ),
            None => Ok(()),
        };
        let Some(chat) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .map(|tab| &mut tab.chat)
        else {
            return;
        };
        chat.apply_undo(prompt_index);
        for notice in undo_notices(undone.as_ref()) {
            match notice {
                UndoNotice::Info(text) => chat.notify_info(text),
                UndoNotice::Warn(text) => chat.notify_warn(text),
            }
        }
        if let Err(error) = persisted {
            chat.notify_error(format!("Saving the session failed: {error}"));
        }
    }
}

/// One line `/undo` shows once it is done.
#[derive(Debug, PartialEq, Eq)]
enum UndoNotice {
    Info(String),
    Warn(String),
}

/// What `/undo` tells the user once the daemon answered, or `None` when
/// this TUI did not run the turn.
fn undo_notices(undone: Option<&koteli_protocol::ChatAgentUndoResult>) -> Vec<UndoNotice> {
    let Some(result) = undone else {
        return vec![UndoNotice::Warn(
            "Took back the last turn's messages; its file changes, if any, stay: \
             this TUI did not run it in this session."
                .into(),
        )];
    };
    // WHY the shared words (I-101 M1): `koteli-cli chat` shows the same
    // result in them.
    let mut notices = vec![UndoNotice::Info(undo::taken_back(&result.reverted))];
    if result.delegated_kept {
        notices.push(UndoNotice::Warn(undo::DELEGATED_KEPT.into()));
    }
    // WHY named (ADR-0025 Decision 3, I-098 S7): a change no snapshot held
    // must not pass for undone.
    notices.extend(
        result
            .not_taken_back
            .iter()
            .map(|note| UndoNotice::Warn(undo::not_taken_back(note))),
    );
    notices
}

/// Ask the daemon to take back `session_ids`, newest first, stopping at the
/// first refusal; `remote` names the daemon when it is a stored remote.
async fn undo_in_daemon(
    endpoint: koteli_protocol::DaemonEndpoint,
    remote: Option<String>,
    conversation_id: String,
    session_ids: Vec<String>,
) -> UndoReply {
    let mut client = koteli_client::DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| {
            let reason =
                koteli_protocol::daemon_not_reachable(remote.as_deref(), &error.to_string());
            undo::refused(&reason, &[])
        })?;
    let mut total = koteli_protocol::ChatAgentUndoResult::default();
    for session_id in session_ids {
        match client
            .chat_agent_undo(conversation_id.clone(), session_id)
            .await
        {
            Ok(result) => {
                total.reverted.extend(result.reverted);
                total.delegated_kept |= result.delegated_kept;
                for note in result.not_taken_back {
                    if !total.not_taken_back.contains(&note) {
                        total.not_taken_back.push(note);
                    }
                }
            }
            Err(koteli_client::ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::MethodNotFound),
                ..
            }) => return Err(undo::UNSUPPORTED.into()),
            Err(error) => return Err(undo::refused(&error.to_string(), &total.reverted)),
        }
    }
    total.reverted.sort();
    total.reverted.dedup();
    Ok(Some(total))
}

#[cfg(test)]
mod undo_notice_tests {
    use super::{UndoNotice, undo_in_daemon, undo_notices};

    /// I-098 S7: `/undo` warns of each change it could not take back,
    /// after its restored files; I-101 M1: in the words `koteli-cli chat`
    /// uses for the same result.
    #[test]
    fn an_undo_warns_of_what_it_could_not_take_back() {
        let result = koteli_protocol::ChatAgentUndoResult {
            reverted: vec!["src/lib.rs".into()],
            not_taken_back: vec!["what its commands changed, as git is not on the PATH".into()],
            ..Default::default()
        };
        assert_eq!(
            undo_notices(Some(&result)),
            [
                UndoNotice::Info("Took back the last turn and restored src/lib.rs.".into()),
                UndoNotice::Warn(
                    "Not taken back: what its commands changed, as git is not on the PATH.".into()
                ),
            ]
        );
        let delegated = koteli_protocol::ChatAgentUndoResult {
            delegated_kept: true,
            ..Default::default()
        };
        assert_eq!(
            undo_notices(Some(&delegated)),
            [
                UndoNotice::Info("Took back the last turn; it changed no files.".into()),
                UndoNotice::Warn("The coding task it delegated keeps its merged change.".into()),
            ]
        );
    }

    /// I-101 M1: an undo that cannot reach its daemon says so as every
    /// client words an unreachable daemon, and that nothing was undone.
    #[tokio::test]
    async fn an_undo_that_cannot_reach_its_daemon_says_so_in_the_shared_words() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let endpoint = koteli_protocol::DaemonEndpoint::new("127.0.0.1", port);
        let message = undo_in_daemon(endpoint, None, "c1".into(), vec!["s1".into()])
            .await
            .unwrap_err();
        assert!(
            message.starts_with("Undo refused (daemon not reachable: "),
            "{message}"
        );
        assert!(message.ends_with("; nothing was undone."), "{message}");
    }
}
