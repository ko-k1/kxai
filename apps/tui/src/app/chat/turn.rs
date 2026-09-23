//! Preparing and dispatching a chat turn, including @-mention candidates.

use super::*;
use crate::model::chat::AutoCompaction;

impl App {
    fn mention_project_root(&self) -> std::path::PathBuf {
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
        let sent = if let Some(chat) = self.chat_model_mut() {
            chat.fit_prepared_turn(&mut turn);
            chat.send_prepared(turn)
        } else {
            false
        };
        if sent {
            self.sync_chat_session();
        }
    }
}
