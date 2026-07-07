use std::path::Path;

use kxai_core::chat::ChatConfig;
use kxai_core::tool::ChatMessage;
use uuid::Uuid;

use crate::model::{
    Mode,
    chat::{AgentType, ChatModel},
};
use crate::session::SessionStore;

use super::App;
use super::config::{
    load_agent_backend, load_agent_tools, resolve_allow_destructive, resolve_project_root,
    resolve_session_kxai_dir,
};
impl App {
    pub fn switch_to_chat(&mut self) {
        if self.chat_model.is_none() {
            self.open_chat_with_agent(AgentType::Ask);
        } else {
            self.mode = Mode::Chat;
        }
    }

    pub fn switch_active_agent(&mut self, agent_type: AgentType) {
        let chat = match self.chat_model.as_mut() {
            Some(c) => c,
            None => {
                self.open_chat_with_agent(agent_type);
                return;
            }
        };

        if chat.agent_busy {
            self.status_message =
                "Agent is busy. Interrupt or wait before switching agents.".into();
            chat.notify_warn("Agent is busy. Interrupt or wait before switching agents.");
            return;
        }

        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root), &self.daemon);
        if let Some((backend, model_name, system_prompt)) =
            load_agent_backend(agent_type, &project_root, &self.daemon)
        {
            let ignore_set =
                kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
            let tools =
                load_agent_tools(agent_type, &root, self.daemon.daemon_client(), ignore_set);
            let allow_destructive =
                resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
            let config = ChatConfig {
                allow_destructive,
                system_prompt,
                ..Default::default()
            };
            chat.current_agent = agent_type;
            chat.switch_agent(backend, tools, config, model_name);
            if let Some(session_id) = self.session_store.current_id {
                self.session_store.update_agent_model(
                    session_id,
                    chat.current_agent.name(),
                    &chat.model_name,
                );
            }
        } else {
            self.status_message = "No LLM provider configured for this agent".into();
        }
    }

    pub fn switch_chat_session(&mut self, session_id: Uuid) {
        if self.chat_model.as_ref().is_some_and(|chat| chat.agent_busy) {
            self.status_message =
                "Agent is busy. Interrupt or wait before switching sessions.".into();
            if let Some(chat) = self.chat_model.as_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before switching sessions.");
            }
            return;
        }

        self.sync_chat_session();

        let Some(info) = self
            .session_store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
        else {
            return;
        };

        let agent_type = agent_type_from_name(&info.agent)
            .or_else(|| self.chat_model.as_ref().map(|chat| chat.current_agent))
            .unwrap_or(AgentType::Ask);
        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root), &self.daemon);

        let Some((backend, model_name, system_prompt)) =
            load_agent_backend(agent_type, &project_root, &self.daemon)
        else {
            self.status_message = "No LLM provider configured for this session's agent".into();
            return;
        };

        let ignore_set =
            kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
        let tools = load_agent_tools(agent_type, &root, self.daemon.daemon_client(), ignore_set);
        let allow_destructive =
            resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
        let config = ChatConfig {
            allow_destructive,
            system_prompt,
            ..Default::default()
        };
        let messages: Vec<ChatMessage> = self
            .session_store
            .load_messages(session_id)
            .into_iter()
            .map(|message| message.message)
            .collect();
        let token_usage = info.token_usage;

        let (agent_name, model_name) = {
            let chat = self.chat_model.get_or_insert_with(|| {
                let mut chat = ChatModel::new(backend.clone(), tools.clone(), config.clone());
                chat.current_agent = agent_type;
                chat.model_name = model_name.clone();
                chat
            });
            chat.current_agent = agent_type;
            chat.switch_agent(backend, tools, config, model_name);
            chat.restore_session(messages, token_usage);
            chat.show_session_picker = false;
            chat.session_search.clear();
            chat.session_picker_selection =
                session_selection_index(&self.session_store.sessions, session_id);
            chat.notify_info(format!("Loaded session: {}", session_display_title(&info)));
            (
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
            )
        };

        self.session_store.current_id = Some(session_id);
        self.discard_transient_shell_session();
        self.active_shell_session = None;
        self.session_store
            .update_agent_model(session_id, &agent_name, &model_name);
        self.mode = Mode::Chat;
    }

    fn open_chat_with_agent(&mut self, agent_type: AgentType) {
        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root), &self.daemon);
        if let Some((backend, model_name, system_prompt)) =
            load_agent_backend(agent_type, &project_root, &self.daemon)
        {
            let daemon_client = self.daemon.daemon_client();
            let ignore_set =
                kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
            let tools = load_agent_tools(agent_type, &root, daemon_client, ignore_set);
            let allow_destructive =
                resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
            let config = ChatConfig {
                allow_destructive,
                system_prompt,
                ..Default::default()
            };
            let mut chat = ChatModel::new(backend, tools, config);
            chat.current_agent = agent_type;
            chat.model_name = model_name;
            self.session_store.current_id = None;
            self.discard_transient_shell_session();
            self.active_shell_session = None;
            self.chat_model = Some(chat);
            self.mode = Mode::Chat;
        } else {
            self.status_message =
                "No LLM provider configured. Set --llm-provider or configure .kxai/kxai.toml"
                    .into();
        }
    }

    pub fn sync_chat_session(&mut self) {
        let Some((has_token_update, agent, model, token_usage, pending)) = (|| {
            let chat = self.chat_model.as_mut()?;
            let has_pending_messages = !chat.pending_session_messages().is_empty();
            let has_token_update = chat.session_token_needs_sync();
            if !has_pending_messages && !has_token_update {
                return None;
            }
            if self.session_store.current_id.is_none() && !has_pending_messages {
                chat.mark_session_token_synced();
                return None;
            }

            Some((
                has_token_update,
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
                chat.token_usage,
                chat.pending_session_messages().to_vec(),
            ))
        })() else {
            return;
        };

        let session_id = self.session_store.ensure_current_session(&agent, &model);
        self.rebind_transient_shell_to_session(session_id);
        for message in pending {
            self.session_store.append_chat_message(
                session_id,
                message,
                &agent,
                &model,
                token_usage,
            );
        }
        if has_token_update {
            self.session_store
                .update_token_usage(session_id, token_usage);
        }
        if let Some(chat) = self.chat_model.as_mut() {
            chat.mark_session_messages_synced();
            if has_token_update {
                chat.mark_session_token_synced();
            }
        }
    }

    pub(super) fn rebind_session_store_to_daemon(&mut self) {
        let kxai_dir = resolve_session_kxai_dir(Path::new(&self.current_dir), &self.daemon);
        if self.session_store.kxai_dir() == kxai_dir.as_path() {
            return;
        }

        self.session_store = SessionStore::from_kxai_dir(&kxai_dir);
        if let Some(chat) = self.chat_model.as_mut() {
            chat.reset_session_sync_tracking();
        }
        self.sync_chat_session();
    }

    pub fn start_new_chat_session(&mut self) {
        if self.chat_model.as_ref().is_some_and(|chat| chat.agent_busy) {
            self.status_message =
                "Agent is busy. Interrupt or wait before starting a new session.".into();
            if let Some(chat) = self.chat_model.as_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before starting a new session.");
            }
            return;
        }

        self.sync_chat_session();
        self.session_store.current_id = None;
        self.discard_transient_shell_session();
        self.active_shell_session = None;

        if let Some(chat) = self.chat_model.as_mut() {
            chat.start_new_session();
            chat.mark_session_messages_synced();
            chat.mark_session_token_synced();
        }
        self.status_message = "Started new session.".into();
        self.mode = Mode::Chat;
    }

    pub fn delete_chat_session(&mut self, session_id: Uuid) {
        self.sync_chat_session();

        if self.chat_model.as_ref().is_some_and(|chat| chat.agent_busy) {
            let message = "Agent is busy. Interrupt or wait before deleting sessions.";
            self.status_message = message.into();
            if let Some(chat) = self.chat_model.as_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn(message);
            }
            return;
        }

        let Some(title) = self
            .session_store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(session_display_title)
        else {
            if let Some(chat) = self.chat_model.as_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn("Session no longer exists.");
            }
            self.clamp_session_picker_to_filter();
            return;
        };

        let was_current = self.session_store.current_id == Some(session_id);
        if !self.session_store.delete_session(session_id) {
            if let Some(chat) = self.chat_model.as_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn("Session no longer exists.");
            }
            self.clamp_session_picker_to_filter();
            return;
        }

        self.shell_sessions.remove(&session_id);
        if self.active_shell_session == Some(session_id) {
            self.active_shell_session = None;
        }

        let message = format!("Deleted session: {title}");
        if let Some(chat) = self.chat_model.as_mut() {
            if was_current {
                chat.clear_deleted_current_session(message);
            } else {
                chat.pending_session_delete = None;
                chat.notify_info(message);
            }
            chat.show_session_picker = true;
        }
        self.clamp_session_picker_to_filter();
        self.mode = Mode::Chat;
    }

    fn clamp_session_picker_to_filter(&mut self) {
        let count = self
            .chat_model
            .as_ref()
            .map(|chat| chat.session_picker_ids(&self.session_store.sessions).len())
            .unwrap_or(0);
        if let Some(chat) = self.chat_model.as_mut() {
            chat.clamp_session_picker_selection(count);
        }
    }

    pub fn compact_chat_session(&mut self) {
        self.sync_chat_session();
        let Some(session_id) = self.session_store.current_id else {
            return;
        };
        let raw_message_count = self.session_store.raw_message_count(session_id);
        let keep = 5;
        let Some((agent, model, compaction)) = self.chat_model.as_mut().and_then(|chat| {
            if chat.agent_busy {
                chat.notify_warn("Agent is busy. Interrupt or wait before compacting.");
                return None;
            }
            let summary = chat.default_compaction_summary(keep);
            chat.compact_with_summary(summary, keep).map(|compaction| {
                (
                    chat.current_agent.name().to_string(),
                    chat.model_name.clone(),
                    compaction,
                )
            })
        }) else {
            return;
        };

        self.session_store
            .archive_compacted_messages(session_id, &compaction.compacted_messages);
        self.session_store
            .set_compact_head(session_id, raw_message_count);
        for message in compaction.active_messages {
            self.session_store
                .append_chat_message(session_id, message, &agent, &model, 0);
        }
        self.session_store.update_token_usage(session_id, 0);
        if let Some(chat) = self.chat_model.as_mut() {
            chat.mark_session_messages_synced();
            chat.mark_session_token_synced();
        }
    }
}
fn agent_type_from_name(name: &str) -> Option<AgentType> {
    let normalized = name.trim().to_ascii_lowercase();
    AgentType::list()
        .iter()
        .copied()
        .find(|agent| agent.name().eq_ignore_ascii_case(&normalized))
        .or(match normalized.as_str() {
            "builder" | "build" => Some(AgentType::Build),
            "planner" | "plan" => Some(AgentType::Plan),
            "architect" | "ask" => Some(AgentType::Ask),
            "code-reviewer" | "reviewer" | "refactor" => Some(AgentType::Refactor),
            _ => None,
        })
}

fn session_selection_index(sessions: &[crate::session::SessionInfo], session_id: Uuid) -> usize {
    let mut recent: Vec<_> = sessions.iter().enumerate().collect();
    recent.sort_by_key(|(_, info)| info.updated_at);
    recent.reverse();
    recent
        .iter()
        .position(|(_, info)| info.id == session_id)
        .unwrap_or(0)
}

fn session_display_title(info: &crate::session::SessionInfo) -> String {
    let title = info.title.trim();
    if title.is_empty() {
        info.id.to_string()
    } else {
        title.to_string()
    }
}
