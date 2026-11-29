//! Chat tab and split-pane creation, closing and focus movement.

use super::*;

impl App {
    pub fn create_blank_chat_tab(&mut self) {
        if self.chat.workspace.is_none() {
            self.open_chat_with_agent(AgentType::Auto);
            return;
        }

        self.sync_chat_session();
        let Some(new_chat) = self
            .chat_model()
            .map(|chat| chat.blank_with_current_defaults("Started a new conversation."))
        else {
            return;
        };

        let focused_has_saved_session = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .is_some_and(|tab| tab.session_id.is_some());
        let replaced_tab_id = (!focused_has_saved_session)
            .then(|| {
                self.chat
                    .workspace
                    .as_ref()
                    .map(ChatWorkspace::focused_tab_id)
            })
            .flatten();
        if focused_has_saved_session {
            if let Some(workspace) = self.chat.workspace.as_mut() {
                let tab_id = workspace.add_tab(None, new_chat);
                workspace.focus_tab(tab_id);
            }
        } else {
            let old_shell_id = self
                .chat
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.focused_tab())
                .and_then(|tab| tab.shell_session_id);
            if let Some(tab) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.focused_tab_mut())
            {
                tab.session_id = None;
                tab.shell_session_id = None;
                tab.chat = new_chat;
            }
            if let Some(shell_id) = old_shell_id {
                self.shell.sessions.remove(&shell_id);
            }
        }
        if let Some(tab_id) = replaced_tab_id {
            self.render.chat_panes.remove(&tab_id);
        }
        self.session.store.current_id = None;
        self.sync_active_shell_session();
        self.connection.status_message = "Started a new conversation.".into();
        self.mode = Mode::Chat;
    }

    pub fn close_focused_chat_tab(&mut self) {
        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            let message = "Agent is busy. Interrupt or wait before closing this tab.";
            self.connection.status_message = message.into();
            self.notify_focused_chat(message);
            return;
        }

        self.sync_chat_session();
        let closing_tab_id = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id);
        let Some(replacement) = self
            .chat_model()
            .map(|chat| chat.blank_with_current_defaults("Started a new conversation."))
        else {
            return;
        };
        let remove_unsaved_shell = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| {
                tab.session_id
                    .is_none()
                    .then_some(tab.shell_session_id)
                    .flatten()
            });
        if let Some(tab_id) = closing_tab_id {
            self.chat.pending_compactions.remove(&tab_id);
            self.chat.pending_undos.remove(&tab_id);
            self.chat.pending_live_observations.remove(&tab_id);
            self.chat.live_observation_checks.remove(&tab_id);
            self.render.chat_panes.remove(&tab_id);
        }
        let closed = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.close_focused_tab(replacement));
        if let Some(shell_id) = remove_unsaved_shell {
            self.shell.sessions.remove(&shell_id);
        }
        if let Some(closed) = closed
            && closed.session_id.is_none()
            && let Some(shell_id) = closed.shell_session_id
        {
            self.shell.sessions.remove(&shell_id);
        }
        self.set_current_session_to_focused();
        self.connection.status_message = "Closed tab.".into();
        self.mode = Mode::Chat;
    }

    pub fn focus_next_chat_tab(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.focus_next_tab();
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_previous_chat_tab(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.focus_previous_tab();
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_tab_index(&mut self, index: usize) {
        let tab_id = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.session_tab_ids().get(index).copied());
        if let Some(tab_id) = tab_id
            && let Some(workspace) = self.chat.workspace.as_mut()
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
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.focus_pane(tab_id);
            workspace.ide.set_focus(ChatRegion::Panes);
        }
        self.set_current_session_to_focused();
    }

    /// Move focus a step in `direction` across chat panes, the terminal pane
    /// below them, and the sidebar to their right.
    pub fn focus_chat_pane_direction(&mut self, direction: SpatialDirection) {
        let pane_hit_areas = self
            .render
            .chat_workspace
            .pane_hit_areas
            .iter()
            .map(|hit| (hit.id, hit.area))
            .collect::<Vec<_>>();
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return;
        };
        let region = workspace.ide.focus();
        let next = match (region, direction) {
            (ChatRegion::Panes, _) if workspace.focus_spatial(direction, &pane_hit_areas) => None,
            (ChatRegion::Panes, SpatialDirection::Down) => Some(ChatRegion::Terminal),
            (ChatRegion::Panes | ChatRegion::Terminal, SpatialDirection::Right) => {
                Some(ChatRegion::Sidebar)
            }
            (ChatRegion::Terminal, SpatialDirection::Up) => Some(ChatRegion::Panes),
            (ChatRegion::Sidebar, SpatialDirection::Left) => Some(ChatRegion::Panes),
            _ => None,
        };
        if let Some(next) = next {
            workspace.ide.set_focus(next);
        }
        self.set_current_session_to_focused();
    }

    /// Focus the terminal pane when it is shown.
    pub fn focus_terminal_pane(&mut self) -> bool {
        self.chat
            .workspace
            .as_mut()
            .is_some_and(|workspace| workspace.ide.set_focus(ChatRegion::Terminal))
    }

    /// Grow (positive) or shrink the shown terminal pane by `delta` rows.
    pub fn grow_terminal_pane(&mut self, delta: i16) {
        let area = self.render.chat_workspace.ide_area;
        if let Some(workspace) = self.chat.workspace.as_mut()
            && workspace.ide.terminal_visible
        {
            workspace.ide.grow_terminal(area, delta);
        }
    }

    /// Grow (positive) or shrink the shown sidebar by `delta` columns.
    pub fn grow_sidebar_pane(&mut self, delta: i16) {
        let area = self.render.chat_workspace.ide_area;
        if let Some(workspace) = self.chat.workspace.as_mut()
            && workspace.ide.sidebar_visible
        {
            workspace.ide.grow_sidebar(area, delta);
        }
    }

    /// Move a region separator to `position` while it is dragged.
    pub fn drag_region_separator(&mut self, separator: RegionSeparator, position: u16) {
        let area = self.render.chat_workspace.ide_area;
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.ide.drag_separator_to(separator, area, position);
        }
    }

    pub fn collapse_chat_to_focused_pane(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.collapse_to_focused_pane();
        }
        self.set_current_session_to_focused();
    }

    pub(super) fn split_or_focus_tab(&mut self, tab_id: ChatTabId) -> bool {
        if self.focused_tab_shows_new_session_page() {
            return self.focus_chat_tab_preserving_split(tab_id);
        }

        let focused_tab_id = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_pane_tab_id);
        let focused_rect = focused_tab_id
            .and_then(|tab_id| self.render.chat_workspace.focused_pane_rect(tab_id))
            .unwrap_or_else(|| Rect::new(0, 0, 120, 30));
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return false;
        };
        let could_split = workspace.can_split() || workspace.is_tab_visible(tab_id);
        let split_or_focused = workspace.split_focused_with_tab(tab_id, focused_rect);
        if !split_or_focused {
            workspace.focus_tab(tab_id);
        }
        split_or_focused || could_split
    }

    pub(super) fn focus_chat_tab_preserving_split(&mut self, tab_id: ChatTabId) -> bool {
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return false;
        };
        workspace.focus_tab(tab_id)
    }

    pub(super) fn rebind_tab_shell_to_session(&mut self, tab_id: ChatTabId, session_id: Uuid) {
        let old_shell_id = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .and_then(|tab| tab.shell_session_id.replace(session_id));
        if let Some(old_shell_id) = old_shell_id {
            if old_shell_id != session_id
                && let Some(shell) = self.shell.sessions.remove(&old_shell_id)
            {
                self.shell.sessions.entry(session_id).or_insert(shell);
            }
            if self.shell.active_session == Some(old_shell_id) {
                self.shell.active_session = Some(session_id);
            }
        }
    }
}
