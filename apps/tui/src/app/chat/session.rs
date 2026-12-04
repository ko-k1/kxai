//! Chat session lifecycle: opening, switching, creating, deleting and picking sessions.

use super::*;
use crate::daemon::ConversationEdit;

impl App {
    /// Make `choice` the focused chat's model and level, and record it on its
    /// session when it has one (a new chat records it with its first turn).
    pub fn set_model_choice(&mut self, choice: crate::model::chat::ModelChoice) {
        let session_id = self.focused_session_id();
        let Some(chat) = self.chat_model_mut() else {
            return;
        };
        chat.model_choice = choice.clone();
        let shown = chat.model_display();
        let persistence_error = session_id.and_then(|session_id| {
            self.session
                .store
                .update_model_choice(
                    session_id,
                    choice.profile.as_deref(),
                    choice.model_id.as_deref(),
                    choice.effort,
                )
                .err()
        });
        if let Some(chat) = self.chat_model_mut() {
            match persistence_error {
                Some(error) => chat.notify_error(format!("Saving the session failed: {error}")),
                None => chat.notify_info(format!("Model: {shown}. It answers from the next turn.")),
            }
        }
    }

    pub fn switch_to_chat(&mut self) {
        if self.chat.workspace.is_none() {
            self.open_chat_with_agent(AgentType::Auto);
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
            self.connection.status_message =
                "Agent is busy. Interrupt or wait before switching agents.".into();
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before switching agents.");
            }
            return;
        }

        let root = self.session.current_dir.clone();
        let ChatRuntime {
            launcher,
            tool_defs,
            config,
            model_name,
            project_root,
            notice,
        } = match build_chat_runtime(
            agent_type,
            &root,
            &self.connection.daemon,
            self.connection.chat_daemon_endpoint.clone(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                self.connection.status_message = error.clone();
                self.notify_focused_chat(format!("Agent activation failed: {error}"));
                return;
            }
        };
        let session_id = self.focused_session_id();
        let Some((agent_name, model_name)) = self.chat_model_mut().map(|chat| {
            chat.current_agent = agent_type;
            chat.project_root = project_root.clone();
            chat.switch_agent(launcher, tool_defs, config, model_name);
            if let Some(notice) = notice {
                chat.notify_warn(notice);
            }
            (
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
            )
        }) else {
            return;
        };
        let persistence_error = session_id.and_then(|session_id| {
            self.session
                .store
                .update_agent_model(session_id, &agent_name, &model_name)
                .err()
        });
        if let Some(error) = persistence_error {
            self.notify_focused_chat(format!("Saving the session failed: {error}"));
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
        // A conversation only the daemon has opens once it is read.
        if self.open_daemon_conversation(session_id, target) {
            return;
        }

        if let Some(tab_id) = self
            .chat
            .workspace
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

        if self.chat.workspace.is_none() {
            let mut workspace = ChatWorkspace::new(chat);
            if let Some(tab) = workspace.focused_tab_mut() {
                tab.session_id = Some(session_id);
                tab.shell_session_id = Some(session_id);
            }
            self.chat.workspace = Some(workspace);
        } else {
            let tab_id = match self.chat.workspace.as_mut() {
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

        self.session.store.current_id = Some(session_id);
        if let Err(error) =
            self.session
                .store
                .update_agent_model(session_id, &agent_name, &model_name)
        {
            self.notify_focused_chat(format!("Saving the session failed: {error}"));
        }
        self.sync_active_shell_session();
        self.queue_live_chat_observation(session_id, 20);
        self.mode = Mode::Chat;
    }

    pub(super) fn load_chat_session_model(
        &mut self,
        session_id: Uuid,
    ) -> Option<(ChatModel, String, String)> {
        let info = self
            .session
            .store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()?;

        let agent_type = agent_type_from_name(&info.agent)
            .or_else(|| self.chat_model().map(|chat| chat.current_agent))
            .unwrap_or(AgentType::Auto);
        let root = self.session.current_dir.clone();
        let ChatRuntime {
            launcher,
            tool_defs,
            config,
            model_name,
            project_root,
            notice,
        } = build_chat_runtime(
            agent_type,
            &root,
            &self.connection.daemon,
            self.connection.chat_daemon_endpoint.clone(),
        )
        .ok()?;
        // A staged retry sidecar (interrupt/error with no durable output)
        // wins; the legacy orphan scan only runs when none is staged.
        let crate::session::OpenedLog {
            messages,
            recovered_turn,
            recovery_error,
        } = self.session.store.open_log(session_id);
        let footers = self.session.store.load_turn_footers(session_id);
        let token_usage = info.token_usage;
        let compact_head = info.compact_head;

        let mut chat = ChatModel::with_launcher(launcher, tool_defs, config);
        chat.bind_conversation(Some(session_id));
        chat.project_root = project_root.clone();
        chat.current_agent = agent_type;
        chat.model_name = model_name;
        let (model_choice, model_notice) = crate::model::chat::restored_choice(
            info.model_profile.as_deref(),
            info.model_id.as_deref(),
            info.reasoning_effort,
            self.connection.daemon.get_agent_profiles(),
        );
        chat.model_choice = model_choice;
        if let Some(notice) = model_notice {
            chat.notify_warn(notice);
        }
        chat.restore_session(
            messages,
            token_usage,
            info.last_telemetry.clone(),
            info.auto_compact_override,
            footers,
            compact_head,
        );
        if let Some(recovered) = recovered_turn {
            chat.restore_retryable_turn(recovered);
        }
        if let Some(error) = recovery_error {
            chat.notify_error(format!("Session recovery failed: {error}"));
        }
        if let Some(notice) = notice {
            chat.notify_warn(notice);
        }
        chat.show_session_picker = false;
        chat.session_picker_split = false;
        chat.session_search.clear();
        chat.session_picker_selection =
            session_selection_index(&self.session.store.sessions, session_id);
        chat.notify_info(format!("Loaded session: {}", session_display_title(&info)));
        let agent_name = chat.current_agent.name().to_string();
        let model_name = chat.model_name.clone();
        Some((chat, agent_name, model_name))
    }

    pub(super) fn open_chat_with_agent(&mut self, agent_type: AgentType) {
        let root = self.session.current_dir.clone();
        let ChatRuntime {
            launcher,
            tool_defs,
            config,
            model_name,
            project_root,
            notice,
        } = match build_chat_runtime(
            agent_type,
            &root,
            &self.connection.daemon,
            self.connection.chat_daemon_endpoint.clone(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                self.connection.status_message = format!("Agent activation failed: {error}");
                return;
            }
        };
        let mut chat = ChatModel::with_launcher(launcher, tool_defs, config);
        chat.current_agent = agent_type;
        chat.model_name = model_name;
        chat.project_root = project_root.clone();
        if let Some(notice) = notice {
            chat.notify_warn(notice);
        }
        self.session.store.current_id = None;
        self.shell.active_session = None;
        self.set_chat_model(chat);
        self.mode = Mode::Chat;
    }

    pub(in crate::app) fn refresh_chat_runtime(&mut self) {
        let root = self.session.current_dir.clone();
        let project_root = resolve_project_root(Path::new(&root));
        let profiles = self.connection.daemon.get_agent_profiles().clone();
        let default_model = self.connection.daemon.get_llm_model().map(str::to_owned);
        let default_window = self.connection.daemon.get_context_window();
        let auto_compact = self.connection.daemon.get_auto_compact();
        let auto_compact_threshold = self.connection.daemon.get_auto_compact_threshold();
        let endpoint = self.connection.chat_daemon_endpoint.clone();
        let turn_root = self.connection.daemon.turn_root(&root);
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return;
        };

        for tab in workspace.tabs_mut() {
            tab.chat.project_root = project_root.clone();
            let agent = tab.chat.current_agent;
            let tool_defs = load_agent_tool_defs(
                agent,
                &root,
                profiles
                    .get(agent.profile_name())
                    .map(|profile| profile.tool_permissions),
            );
            let Ok(tool_defs) = tool_defs else {
                continue;
            };
            let model = profiles
                .get(agent.profile_name())
                .map(|profile| profile.model.clone())
                .or_else(|| default_model.clone())
                .unwrap_or_else(|| "daemon".into());
            let launcher = std::sync::Arc::new(crate::daemon::DaemonTurnLauncher::new(
                endpoint.clone(),
                agent.profile_name(),
                turn_root.clone(),
            ));
            tab.chat.replace_turn_runtime(launcher, tool_defs, model);
            // Same precedence as `load_agent_launcher`: the agent's profile,
            // then the daemon-wide window.
            let context_window = profiles
                .get(agent.profile_name())
                .and_then(|profile| profile.context_window)
                .or(default_window);
            tab.chat
                .apply_daemon_limits(context_window, auto_compact, auto_compact_threshold);
        }
    }

    pub fn start_new_chat_session(&mut self) {
        self.create_blank_chat_tab();
    }

    pub fn show_chat_session_picker(&mut self, split: bool) {
        self.sync_chat_session();
        if let Err(error) = self.session.store.refresh_index()
            && let Some(chat) = self.chat_model_mut()
        {
            chat.notify_error(format!("Session refresh failed: {error}"));
        }
        let split = split && !self.focused_tab_shows_new_session_page();
        // WHY here: the picker is where another client's conversations are
        // found, so it asks the daemon each time it opens.
        self.refresh_daemon_conversations();
        let current_id = self.focused_session_id();
        let selection = {
            let sessions = self.picker_sessions();
            let ids = self
                .chat_model()
                .map(|chat| chat.session_picker_ids(&sessions))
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
            chat.session_rename = None;
            chat.pending_session_delete = None;
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            chat.clear_input();
        }
    }

    pub(super) fn focused_tab_shows_new_session_page(&self) -> bool {
        self.chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .is_some_and(|tab| {
                tab.chat.entries.is_empty()
                    && !tab.chat.agent_busy
                    && tab.chat.pending_confirmation.is_none()
            })
    }

    pub fn delete_chat_session(&mut self, session_id: Uuid) {
        if self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab_for_session(session_id))
            .and_then(|tab_id| {
                self.chat
                    .workspace
                    .as_ref()
                    .and_then(|workspace| workspace.tab(tab_id))
            })
            .is_some_and(|tab| tab.chat.agent_busy)
        {
            let message = "Agent is busy. Interrupt or wait before deleting sessions.";
            self.connection.status_message = message.into();
            if let Some(chat) = self.chat_model_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn(message);
            }
            return;
        }

        self.sync_chat_session();

        if !self
            .picker_sessions()
            .iter()
            .any(|session| session.id == session_id)
        {
            self.session_gone();
            return;
        }
        if let Some(chat) = self.chat_model_mut() {
            chat.pending_session_delete = None;
            chat.show_session_picker = true;
        }
        // WHY the daemon first: it keeps its own copy, which a local delete
        // alone would leave to come back in the next listing.
        if !self.send_daemon_edit(session_id, ConversationEdit::Delete) {
            self.finish_session_delete(session_id);
        }
    }

    /// Delete `session_id` here, once the daemon deleted its copy or keeps
    /// none.
    pub(super) fn finish_session_delete(&mut self, session_id: Uuid) {
        let Some(title) = self
            .picker_sessions()
            .iter()
            .find(|session| session.id == session_id)
            .map(session_display_title)
        else {
            self.session_gone();
            return;
        };
        self.chat
            .daemon_conversations
            .retain(|summary| Uuid::parse_str(&summary.session_id).ok() != Some(session_id));
        let local = self
            .session
            .store
            .sessions
            .iter()
            .any(|session| session.id == session_id);
        if local && !self.session.store.delete_session(session_id) {
            if let Some(chat) = self.chat_model_mut() {
                chat.show_session_picker = true;
                chat.notify_error("Deleting the local copy of the session failed.");
            }
            self.clamp_session_picker_to_filter();
            return;
        }

        self.shell.sessions.remove(&session_id);
        if self.shell.active_session == Some(session_id) {
            self.shell.active_session = None;
        }

        let message = format!("Deleted session: {title}");
        let mut notified = false;
        if let Some(workspace) = self.chat.workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                if tab.session_id == Some(session_id) {
                    self.chat.pending_live_observations.remove(&tab.id);
                    self.chat.live_observation_checks.remove(&tab.id);
                    tab.session_id = None;
                    tab.chat.bind_conversation(None);
                    tab.shell_session_id = None;
                    tab.chat.clear_deleted_current_session(message.clone());
                    tab.chat.show_session_picker = true;
                    notified = true;
                }
            }
        }
        if let Some(chat) = self.chat_model_mut() {
            chat.pending_session_delete = None;
            chat.show_session_picker = true;
            if !notified {
                chat.notify_info(message);
            }
        }
        self.clamp_session_picker_to_filter();
        self.set_current_session_to_focused();
        self.mode = Mode::Chat;
    }

    /// Rename `session_id` to `title`: the daemon's copy first, then the
    /// local one. The editor stays open until the rename lands.
    pub fn rename_chat_session(&mut self, session_id: Uuid, title: &str) {
        let title = crate::session::normalize_session_title(title);
        if title.is_empty() {
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Session title cannot be blank.");
            }
            return;
        }
        if !self
            .picker_sessions()
            .iter()
            .any(|session| session.id == session_id)
        {
            self.session_gone();
            return;
        }
        if !self.send_daemon_edit(session_id, ConversationEdit::Rename(title.clone())) {
            self.finish_session_rename(session_id, &title);
        }
    }

    /// Rename `session_id` here, once the daemon renamed its copy or keeps
    /// none.
    pub(super) fn finish_session_rename(&mut self, session_id: Uuid, title: &str) {
        let mut found = false;
        for summary in &mut self.chat.daemon_conversations {
            if Uuid::parse_str(&summary.session_id).ok() == Some(session_id) {
                summary.title = Some(title.to_owned());
                found = true;
            }
        }
        if self
            .session
            .store
            .sessions
            .iter()
            .any(|session| session.id == session_id)
        {
            if let Err(error) = self.session.store.rename_session(session_id, title) {
                if let Some(chat) = self.chat_model_mut() {
                    chat.notify_error(format!("Session rename failed: {error}"));
                }
                return;
            }
            found = true;
        }
        if !found {
            self.session_gone();
            return;
        }
        let message = format!("Renamed session to \"{title}\".");
        self.connection.status_message = message.clone();
        if let Some(chat) = self.chat_model_mut() {
            chat.session_rename = None;
            chat.notify_info(message);
        }
        self.clamp_session_picker_to_filter();
    }

    /// Tell the user the picked conversation is gone, and keep the picker.
    fn session_gone(&mut self) {
        if let Some(chat) = self.chat_model_mut() {
            chat.pending_session_delete = None;
            chat.session_rename = None;
            chat.show_session_picker = true;
            chat.notify_warn("Session no longer exists.");
        }
        self.clamp_session_picker_to_filter();
    }

    pub(super) fn clamp_session_picker_to_filter(&mut self) {
        let sessions = self.picker_sessions();
        let count = self
            .chat_model()
            .map(|chat| chat.session_picker_ids(&sessions).len())
            .unwrap_or(0);
        if let Some(chat) = self.chat_model_mut() {
            chat.clamp_session_picker_selection(count);
        }
    }

    fn close_focused_session_picker(&mut self) {
        if let Some(chat) = self.chat_model_mut() {
            chat.show_session_picker = false;
            chat.session_picker_split = false;
            chat.session_rename = None;
            chat.pending_session_delete = None;
            chat.session_search.clear();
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
            "auto" => Some(AgentType::Auto),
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
