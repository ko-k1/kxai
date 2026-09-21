//! Preparing and dispatching a chat turn, including @-mention candidates.

use super::*;

impl App {
    fn mention_project_root(&self) -> std::path::PathBuf {
        resolve_project_root(Path::new(&self.session.current_dir))
    }

    pub fn refresh_chat_mention_candidates(&mut self) {
        let supports_agents = self
            .chat_model()
            .is_some_and(|chat| chat.has_tool("run_agent_task"));
        let agents = if supports_agents {
            self.connection
                .daemon
                .get_agent_profiles()
                .iter()
                .filter(|(name, _)| name.as_str() != "compactor")
                .map(|(name, profile)| (name.clone(), profile.description.clone()))
                .collect()
        } else {
            Vec::new()
        };
        let candidates =
            ProjectContext::new(self.mention_project_root()).mention_candidates(agents);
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

        let should_compact = self
            .chat_model()
            .is_some_and(|chat| chat.should_auto_compact_turn(&turn.messages));
        if should_compact && self.start_chat_compaction(Some(turn.clone()), true) {
            return;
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
