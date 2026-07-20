use std::path::Path;

use kxai_core::chat::ChatConfig;
use kxai_core::tool::ChatMessage;
use ratatui::layout::Rect;
use uuid::Uuid;

use crate::model::{
    Mode,
    chat::{AgentType, ChatModel, ChatTabId, ChatWorkspace, SpatialDirection},
};
use crate::session::SessionStore;

use super::App;
use super::config::{
    load_agent_backend, load_agent_tools, resolve_allow_destructive, resolve_project_root,
    resolve_session_kxai_dir,
};

#[derive(Clone, Copy)]
enum ChatOpenTarget {
    FocusedPane,
    SplitPane,
}

struct ChatSyncJob {
    tab_id: ChatTabId,
    session_id: Option<Uuid>,
    has_token_update: bool,
    agent: String,
    model: String,
    token_usage: u64,
    pending: Vec<ChatMessage>,
}

impl App {
    pub fn switch_to_chat(&mut self) {
        if self.chat_workspace.is_none() {
            self.open_chat_with_agent(AgentType::Ask);
        } else {
            self.mode = Mode::Chat;
            self.set_current_session_to_focused();
        }
    }

    pub fn switch_active_agent(&mut self, agent_type: AgentType) {
        if self.chat_model().is_none() {
            self.open_chat_with_agent(agent_type);
            return;
        }

        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            self.status_message =
                "Agent is busy. Interrupt or wait before switching agents.".into();
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before switching agents.");
            }
            return;
        }

        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root));
        let (backend, model_name, system_prompt) =
            load_agent_backend(agent_type, &self.daemon, self.chat_daemon_port.clone());
        let ignore_set =
            kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
        let tools = load_agent_tools(
            agent_type,
            &root,
            self.daemon.daemon_client(),
            self.daemon.get_project_root(),
            ignore_set,
        );
        let allow_destructive =
            resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
        let config = ChatConfig {
            allow_destructive,
            system_prompt,
            ..Default::default()
        };
        let session_id = self.focused_session_id();
        let Some((agent_name, model_name)) = self.chat_model_mut().map(|chat| {
            chat.current_agent = agent_type;
            chat.switch_agent(backend, tools, config, model_name);
            (
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
            )
        }) else {
            return;
        };
        if let Some(session_id) = session_id {
            self.session_store
                .update_agent_model(session_id, &agent_name, &model_name);
        }
    }

    pub fn switch_chat_session(&mut self, session_id: Uuid) {
        self.open_chat_session(session_id, ChatOpenTarget::FocusedPane);
    }

    pub fn switch_chat_session_in_split(&mut self, session_id: Uuid) {
        self.open_chat_session(session_id, ChatOpenTarget::SplitPane);
    }

    fn open_chat_session(&mut self, session_id: Uuid, target: ChatOpenTarget) {
        self.sync_chat_session();
        self.close_focused_session_picker();

        if let Some(tab_id) = self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.tab_for_session(session_id))
        {
            match target {
                ChatOpenTarget::FocusedPane => {
                    self.focus_chat_tab_preserving_split(tab_id);
                }
                ChatOpenTarget::SplitPane => {
                    if !self.split_or_focus_tab(tab_id) {
                        self.notify_focused_chat("Split limit reached; opened as a tab.");
                    }
                }
            }
            self.set_current_session_to_focused();
            self.mode = Mode::Chat;
            return;
        }

        let Some((chat, agent_name, model_name)) = self.load_chat_session_model(session_id) else {
            return;
        };

        if self.chat_workspace.is_none() {
            let mut workspace = ChatWorkspace::new(chat);
            if let Some(tab) = workspace.focused_tab_mut() {
                tab.session_id = Some(session_id);
                tab.shell_session_id = Some(session_id);
            }
            self.chat_workspace = Some(workspace);
        } else {
            let tab_id = match self.chat_workspace.as_mut() {
                Some(workspace) => workspace.add_tab(Some(session_id), chat),
                None => return,
            };
            match target {
                ChatOpenTarget::FocusedPane => {
                    self.focus_chat_tab_preserving_split(tab_id);
                }
                ChatOpenTarget::SplitPane => {
                    if !self.split_or_focus_tab(tab_id) {
                        self.notify_focused_chat("Split limit reached; opened as a tab.");
                    }
                }
            }
        }

        self.session_store.current_id = Some(session_id);
        self.session_store
            .update_agent_model(session_id, &agent_name, &model_name);
        self.sync_active_shell_session();
        self.mode = Mode::Chat;
    }

    fn load_chat_session_model(&mut self, session_id: Uuid) -> Option<(ChatModel, String, String)> {
        let info = self
            .session_store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()?;

        let agent_type = agent_type_from_name(&info.agent)
            .or_else(|| self.chat_model().map(|chat| chat.current_agent))
            .unwrap_or(AgentType::Ask);
        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root));

        let (backend, model_name, system_prompt) =
            load_agent_backend(agent_type, &self.daemon, self.chat_daemon_port.clone());

        let ignore_set =
            kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
        let tools = load_agent_tools(
            agent_type,
            &root,
            self.daemon.daemon_client(),
            self.daemon.get_project_root(),
            ignore_set,
        );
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

        let mut chat = ChatModel::new(backend, tools, config);
        chat.current_agent = agent_type;
        chat.model_name = model_name;
        chat.restore_session(messages, token_usage);
        chat.show_session_picker = false;
        chat.session_picker_split = false;
        chat.session_search.clear();
        chat.session_picker_selection =
            session_selection_index(&self.session_store.sessions, session_id);
        chat.notify_info(format!("Loaded session: {}", session_display_title(&info)));
        let agent_name = chat.current_agent.name().to_string();
        let model_name = chat.model_name.clone();
        Some((chat, agent_name, model_name))
    }

    fn open_chat_with_agent(&mut self, agent_type: AgentType) {
        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root));
        let (backend, model_name, system_prompt) =
            load_agent_backend(agent_type, &self.daemon, self.chat_daemon_port.clone());
        let daemon_client = self.daemon.daemon_client();
        let ignore_set =
            kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
        let tools = load_agent_tools(
            agent_type,
            &root,
            daemon_client,
            self.daemon.get_project_root(),
            ignore_set,
        );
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
        self.active_shell_session = None;
        self.set_chat_model(chat);
        self.mode = Mode::Chat;
    }

    pub fn sync_chat_session(&mut self) {
        let jobs = self.collect_chat_sync_jobs();
        if jobs.is_empty() {
            self.set_current_session_to_focused();
            return;
        }

        let mut synced = Vec::with_capacity(jobs.len());
        for job in jobs {
            let session_id = match job.session_id {
                Some(session_id) => session_id,
                None => self.session_store.create_session(&job.agent, &job.model),
            };
            for message in job.pending {
                self.session_store.append_chat_message(
                    session_id,
                    message,
                    &job.agent,
                    &job.model,
                    job.token_usage,
                );
            }
            if job.has_token_update {
                self.session_store
                    .update_token_usage(session_id, job.token_usage);
            }
            synced.push((job.tab_id, session_id, job.has_token_update));
        }

        for (tab_id, session_id, has_token_update) in synced {
            self.rebind_tab_shell_to_session(tab_id, session_id);
            if let Some(tab) = self
                .chat_workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(tab_id))
            {
                tab.session_id = Some(session_id);
                tab.chat.mark_session_messages_synced();
                if has_token_update {
                    tab.chat.mark_session_token_synced();
                }
            }
        }
        self.set_current_session_to_focused();
    }

    fn collect_chat_sync_jobs(&mut self) -> Vec<ChatSyncJob> {
        let Some(workspace) = self.chat_workspace.as_mut() else {
            return Vec::new();
        };
        let mut jobs = Vec::new();
        for tab in workspace.tabs_mut() {
            let has_pending_messages = !tab.chat.pending_session_messages().is_empty();
            let has_token_update = tab.chat.session_token_needs_sync();
            if !has_pending_messages && !has_token_update {
                continue;
            }
            if tab.session_id.is_none() && !has_pending_messages {
                tab.chat.mark_session_token_synced();
                continue;
            }
            jobs.push(ChatSyncJob {
                tab_id: tab.id,
                session_id: tab.session_id,
                has_token_update,
                agent: tab.chat.current_agent.name().to_string(),
                model: tab.chat.model_name.clone(),
                token_usage: tab.chat.token_usage,
                pending: tab.chat.pending_session_messages().to_vec(),
            });
        }
        jobs
    }

    pub(super) fn rebind_session_store_to_daemon(&mut self) {
        let kxai_dir = resolve_session_kxai_dir(self.daemon.get_project_root());
        if self.session_store.kxai_dir() == kxai_dir.as_path() {
            return;
        }

        self.session_store = SessionStore::from_kxai_dir(&kxai_dir);
        self.shell_sessions.clear();
        self.active_shell_session = None;
        if let Some(workspace) = self.chat_workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                tab.session_id = None;
                tab.shell_session_id = None;
                tab.shell_visible = false;
                tab.chat.reset_session_sync_tracking();
            }
        }
        self.sync_chat_session();
    }

    pub(super) fn refresh_chat_runtime(&mut self) {
        let root = self.current_dir.clone();
        let project_root = resolve_project_root(Path::new(&root));
        let ignore_set =
            kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
        let daemon_client = self.daemon.daemon_client();
        let daemon_root = self.daemon.get_project_root().map(str::to_owned);
        let profiles = self.daemon.get_agent_profiles().clone();
        let default_model = self.daemon.get_llm_model().map(str::to_owned);
        let Some(workspace) = self.chat_workspace.as_mut() else {
            return;
        };

        for tab in workspace.tabs_mut() {
            let agent = tab.chat.current_agent;
            let tools = load_agent_tools(
                agent,
                &root,
                daemon_client.clone(),
                daemon_root.as_deref(),
                ignore_set.clone(),
            );
            let model = profiles
                .get(agent.profile_name())
                .map(|profile| profile.model.clone())
                .or_else(|| default_model.clone())
                .unwrap_or_else(|| "daemon".into());
            tab.chat.replace_runtime(tools, model);
        }
    }

    pub fn start_new_chat_session(&mut self) {
        self.create_blank_chat_tab();
    }

    pub fn create_blank_chat_tab(&mut self) {
        if self.chat_workspace.is_none() {
            self.open_chat_with_agent(AgentType::Ask);
            return;
        }

        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            let message = "Agent is busy. Interrupt or wait before starting a new session.";
            self.status_message = message.into();
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn(message);
            }
            return;
        }

        self.sync_chat_session();
        let Some(new_chat) = self
            .chat_model()
            .map(|chat| chat.blank_with_current_defaults("Started new session."))
        else {
            return;
        };

        let focused_has_saved_session = self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .is_some_and(|tab| tab.session_id.is_some());
        if focused_has_saved_session {
            if let Some(workspace) = self.chat_workspace.as_mut() {
                let tab_id = workspace.add_tab(None, new_chat);
                workspace.focus_tab(tab_id);
            }
        } else {
            let old_shell_id = self
                .chat_workspace
                .as_ref()
                .and_then(|workspace| workspace.focused_tab())
                .and_then(|tab| tab.shell_session_id);
            if let Some(tab) = self
                .chat_workspace
                .as_mut()
                .and_then(|workspace| workspace.focused_tab_mut())
            {
                tab.session_id = None;
                tab.shell_session_id = None;
                tab.shell_visible = false;
                tab.chat = new_chat;
            }
            if let Some(shell_id) = old_shell_id {
                self.shell_sessions.remove(&shell_id);
            }
        }
        self.session_store.current_id = None;
        self.sync_active_shell_session();
        self.status_message = "Started new session.".into();
        self.mode = Mode::Chat;
    }

    pub fn close_focused_chat_tab(&mut self) {
        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            let message = "Agent is busy. Interrupt or wait before closing this tab.";
            self.status_message = message.into();
            self.notify_focused_chat(message);
            return;
        }

        self.sync_chat_session();
        let Some(replacement) = self
            .chat_model()
            .map(|chat| chat.blank_with_current_defaults("Started new session."))
        else {
            return;
        };
        let remove_unsaved_shell = self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| {
                tab.session_id
                    .is_none()
                    .then_some(tab.shell_session_id)
                    .flatten()
            });
        let closed = self
            .chat_workspace
            .as_mut()
            .and_then(|workspace| workspace.close_focused_tab(replacement));
        if let Some(shell_id) = remove_unsaved_shell {
            self.shell_sessions.remove(&shell_id);
        }
        if let Some(closed) = closed
            && closed.session_id.is_none()
            && let Some(shell_id) = closed.shell_session_id
        {
            self.shell_sessions.remove(&shell_id);
        }
        self.set_current_session_to_focused();
        self.status_message = "Closed tab.".into();
        self.mode = Mode::Chat;
    }

    pub fn focus_next_chat_tab(&mut self) {
        if let Some(workspace) = self.chat_workspace.as_mut() {
            workspace.focus_next_tab();
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_previous_chat_tab(&mut self) {
        if let Some(workspace) = self.chat_workspace.as_mut() {
            workspace.focus_previous_tab();
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_tab_index(&mut self, index: usize) {
        let tab_id = self.chat_workspace.as_ref().and_then(|workspace| {
            workspace
                .tabs()
                .iter()
                .filter(|tab| tab.session_id.is_some())
                .nth(index)
                .map(|tab| tab.id)
        });
        if let Some(tab_id) = tab_id
            && let Some(workspace) = self.chat_workspace.as_mut()
        {
            workspace.focus_tab(tab_id);
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_tab(&mut self, tab_id: ChatTabId) {
        if self.focus_chat_tab_preserving_split(tab_id) {
            self.set_current_session_to_focused();
        }
    }

    pub fn split_chat_tab(&mut self, tab_id: ChatTabId) {
        if !self.split_or_focus_tab(tab_id) {
            self.notify_focused_chat("Split limit reached; opened as a tab.");
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_pane(&mut self, tab_id: ChatTabId) {
        if let Some(workspace) = self.chat_workspace.as_mut() {
            workspace.focus_pane(tab_id);
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_pane_direction(&mut self, direction: SpatialDirection) {
        if let Some(workspace) = self.chat_workspace.as_mut() {
            workspace.focus_spatial(direction);
        }
        self.set_current_session_to_focused();
    }

    pub fn collapse_chat_to_focused_pane(&mut self) {
        if let Some(workspace) = self.chat_workspace.as_mut() {
            workspace.collapse_to_focused_pane();
        }
        self.set_current_session_to_focused();
    }

    fn split_or_focus_tab(&mut self, tab_id: ChatTabId) -> bool {
        if self.focused_tab_shows_new_session_page() {
            return self.focus_chat_tab_preserving_split(tab_id);
        }

        let focused_rect = self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_pane_rect())
            .unwrap_or_else(|| Rect::new(0, 0, 120, 30));
        let Some(workspace) = self.chat_workspace.as_mut() else {
            return false;
        };
        let could_split = workspace.can_split() || workspace.is_tab_visible(tab_id);
        let split_or_focused = workspace.split_focused_with_tab(tab_id, focused_rect);
        if !split_or_focused {
            workspace.focus_tab(tab_id);
        }
        split_or_focused || could_split
    }

    fn focus_chat_tab_preserving_split(&mut self, tab_id: ChatTabId) -> bool {
        let Some(workspace) = self.chat_workspace.as_mut() else {
            return false;
        };
        workspace.focus_tab(tab_id)
    }

    pub fn show_chat_session_picker(&mut self, split: bool) {
        self.sync_chat_session();
        let split = split && !self.focused_tab_shows_new_session_page();
        let current_id = self.focused_session_id();
        let selection = {
            let ids = self
                .chat_model()
                .map(|chat| chat.session_picker_ids(&self.session_store.sessions))
                .unwrap_or_default();
            ids.iter()
                .position(|id| Some(*id) == current_id)
                .unwrap_or(0)
        };
        if let Some(chat) = self.chat_model_mut() {
            chat.clear_session_search();
            chat.show_session_picker = true;
            chat.session_picker_split = split;
            chat.session_picker_selection = selection;
            chat.pending_session_delete = None;
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            chat.input.clear();
            chat.cursor = 0;
        }
    }

    fn focused_tab_shows_new_session_page(&self) -> bool {
        self.chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .is_some_and(|tab| {
                tab.chat.entries.is_empty()
                    && !tab.chat.agent_busy
                    && tab.chat.pending_confirmation.is_none()
                    && !tab.shell_visible
            })
    }

    pub fn delete_chat_session(&mut self, session_id: Uuid) {
        if self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.tab_for_session(session_id))
            .and_then(|tab_id| {
                self.chat_workspace
                    .as_ref()
                    .and_then(|workspace| workspace.tab(tab_id))
            })
            .is_some_and(|tab| tab.chat.agent_busy)
        {
            let message = "Agent is busy. Interrupt or wait before deleting sessions.";
            self.status_message = message.into();
            if let Some(chat) = self.chat_model_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn(message);
            }
            return;
        }

        self.sync_chat_session();

        let Some(title) = self
            .session_store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(session_display_title)
        else {
            if let Some(chat) = self.chat_model_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn("Session no longer exists.");
            }
            self.clamp_session_picker_to_filter();
            return;
        };

        if !self.session_store.delete_session(session_id) {
            if let Some(chat) = self.chat_model_mut() {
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
        let mut notified = false;
        if let Some(workspace) = self.chat_workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                if tab.session_id == Some(session_id) {
                    tab.session_id = None;
                    tab.shell_session_id = None;
                    tab.shell_visible = false;
                    tab.chat.clear_deleted_current_session(message.clone());
                    tab.chat.show_session_picker = true;
                    notified = true;
                }
            }
        }
        if !notified && let Some(chat) = self.chat_model_mut() {
            chat.pending_session_delete = None;
            chat.show_session_picker = true;
            chat.notify_info(message);
        }
        self.clamp_session_picker_to_filter();
        self.set_current_session_to_focused();
        self.mode = Mode::Chat;
    }

    fn clamp_session_picker_to_filter(&mut self) {
        let count = self
            .chat_model()
            .map(|chat| chat.session_picker_ids(&self.session_store.sessions).len())
            .unwrap_or(0);
        if let Some(chat) = self.chat_model_mut() {
            chat.clamp_session_picker_selection(count);
        }
    }

    pub fn compact_chat_session(&mut self) {
        self.sync_chat_session();
        let Some(session_id) = self.focused_session_id() else {
            return;
        };
        let raw_message_count = self.session_store.raw_message_count(session_id);
        let keep = 5;
        let Some((agent, model, compaction)) = self.chat_model_mut().and_then(|chat| {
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
        if let Some(chat) = self.chat_model_mut() {
            chat.mark_session_messages_synced();
            chat.mark_session_token_synced();
        }
    }

    pub(super) fn focused_session_id(&self) -> Option<Uuid> {
        self.chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.session_id)
    }

    pub(super) fn set_current_session_to_focused(&mut self) {
        self.session_store.current_id = self.focused_session_id();
        self.sync_active_shell_session();
    }

    fn close_focused_session_picker(&mut self) {
        if let Some(chat) = self.chat_model_mut() {
            chat.show_session_picker = false;
            chat.session_picker_split = false;
            chat.pending_session_delete = None;
            chat.session_search.clear();
        }
    }

    fn notify_focused_chat(&mut self, message: impl Into<String>) {
        let message = message.into();
        if let Some(chat) = self.chat_model_mut() {
            chat.notify_warn(message);
        }
    }

    fn rebind_tab_shell_to_session(&mut self, tab_id: ChatTabId, session_id: Uuid) {
        let old_shell_id = self
            .chat_workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .and_then(|tab| tab.shell_session_id.replace(session_id));
        if let Some(old_shell_id) = old_shell_id {
            if old_shell_id != session_id
                && let Some(shell) = self.shell_sessions.remove(&old_shell_id)
            {
                self.shell_sessions.entry(session_id).or_insert(shell);
            }
            if self.active_shell_session == Some(old_shell_id) {
                self.active_shell_session = Some(session_id);
            }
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
