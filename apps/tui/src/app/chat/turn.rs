//! Preparing and dispatching a chat turn, including @-mention candidates.

use super::*;
use crate::model::chat::AutoCompaction;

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

    pub fn send_prepared_chat_turn(&mut self, mut turn: PreparedChatTurn) {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return;
        };
        if let Some(pending) = self.chat.pending_compactions.get_mut(&tab_id) {
            if pending.queued_turn.is_none() {
                pending.queued_turn = Some(turn);
            }
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_info("Queued until compaction finishes.");
            }
            return;
        }

        let plan = self.chat_model().map_or(AutoCompaction::NotDue, |chat| {
            chat.auto_compaction_for(&turn.messages)
        });
        match plan {
            AutoCompaction::Compact { .. } => {
                if self.start_chat_compaction(Some(turn.clone()), true) {
                    return;
                }
            }
            AutoCompaction::Unhelpful {
                fixed_tokens,
                window,
            } => {
                if let Some(chat) = self.chat_model_mut() {
                    chat.warn_unhelpful_auto_compaction(fixed_tokens, window);
                }
            }
            AutoCompaction::NotDue | AutoCompaction::NothingToCut => {}
        }
        // WHY before sending: the session's first turn is the one with no
        // message yet (ADR-0023 decision 5).
        let first_turn = self
            .chat_model()
            .is_some_and(|chat| chat.messages.is_empty());
        let sent = if let Some(chat) = self.chat_model_mut() {
            chat.fit_prepared_turn(&mut turn);
            chat.send_prepared(turn)
        } else {
            false
        };
        if sent {
            self.sync_chat_session();
            if first_turn {
                self.request_first_turn_mcp();
            }
        }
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
        let (Some(conversation_id), Some(endpoint)) = (conversation_id, endpoint) else {
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Not connected to the daemon; nothing was undone.");
            }
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(undo_in_daemon(endpoint, conversation_id, plan.session_ids).await);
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
            "Removed the last turn. Its file changes, if any, were not undone: \
             this TUI did not run it in this session."
                .into(),
        )];
    };
    let mut notices = vec![if result.reverted.is_empty() {
        UndoNotice::Info("Removed the last turn; it left no file changes to undo.".into())
    } else {
        UndoNotice::Info(format!(
            "Undid the last turn and restored {}.",
            result.reverted.join(", ")
        ))
    }];
    if result.delegated_kept {
        notices.push(UndoNotice::Warn(
            "The turn's delegated coding task merged its change; that stays.".into(),
        ));
    }
    // WHY named (ADR-0025 Decision 3, I-098 S7): a change no snapshot held
    // must not pass for undone.
    notices.extend(
        result
            .not_taken_back
            .iter()
            .map(|note| UndoNotice::Warn(format!("Not taken back: {note}."))),
    );
    notices
}

/// Ask the daemon to take back `session_ids`, newest first, stopping at the
/// first refusal.
async fn undo_in_daemon(
    endpoint: koteli_protocol::DaemonEndpoint,
    conversation_id: String,
    session_ids: Vec<String>,
) -> UndoReply {
    let mut client = koteli_client::DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| format!("Cannot reach the daemon; nothing was undone: {error}"))?;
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
            }) => return Err("This daemon cannot undo file changes; nothing was undone.".into()),
            Err(error) => {
                let restored = if total.reverted.is_empty() {
                    "nothing was undone".to_string()
                } else {
                    format!(
                        "already restored {}; the turn stays",
                        total.reverted.join(", ")
                    )
                };
                return Err(format!("Undo refused ({error}); {restored}."));
            }
        }
    }
    total.reverted.sort();
    total.reverted.dedup();
    Ok(Some(total))
}

#[cfg(test)]
mod undo_notice_tests {
    use super::{UndoNotice, undo_notices};

    /// I-098 S7: `/undo` warns of each change it could not take back,
    /// after its restored files.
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
                UndoNotice::Info("Undid the last turn and restored src/lib.rs.".into()),
                UndoNotice::Warn(
                    "Not taken back: what its commands changed, as git is not on the PATH.".into()
                ),
            ]
        );
        assert_eq!(
            undo_notices(Some(&koteli_protocol::ChatAgentUndoResult::default())),
            [UndoNotice::Info(
                "Removed the last turn; it left no file changes to undo.".into()
            )]
        );
    }
}
