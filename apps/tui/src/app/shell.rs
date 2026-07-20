use std::path::Path;

use crate::model::Mode;
use crate::shell::{ShellKeyAction, ShellSession, key_event_to_shell_action};
use uuid::Uuid;

use super::App;
impl App {
    pub fn shell_pane_visible(&self) -> bool {
        let Some(tab) = self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
        else {
            return false;
        };
        tab.shell_visible
            && tab
                .shell_session_id
                .is_some_and(|session_id| self.shell_sessions.contains_key(&session_id))
    }

    pub fn shell_input_active(&self) -> bool {
        if self.mode != Mode::Chat || !self.shell_pane_visible() {
            return false;
        }

        self.chat_model().is_some_and(|chat| {
            chat.pending_confirmation.is_none()
                && !chat.show_help
                && !chat.show_agent_picker
                && !chat.show_theme_picker
                && !chat.show_session_picker
        })
    }

    pub fn open_shell_pane(&mut self) {
        self.sync_chat_session();

        if self.chat_workspace.is_none() {
            return;
        }
        let Some(session_id) = self.shell_session_id_for_open() else {
            return;
        };

        let should_restart = self
            .shell_sessions
            .get(&session_id)
            .is_none_or(|shell| !shell.is_alive());
        if should_restart {
            match ShellSession::new(Path::new(&self.current_dir)) {
                Ok(shell) => {
                    self.shell_sessions.insert(session_id, shell);
                }
                Err(err) => {
                    if let Some(chat) = self.chat_model_mut() {
                        chat.notify_error(format!("Failed to open shell: {err}"));
                    }
                    return;
                }
            }
        }

        if let Some(chat) = self.chat_model_mut() {
            chat.input.clear();
            chat.cursor = 0;
        }
        if let Some(tab) = self
            .chat_workspace
            .as_mut()
            .and_then(|workspace| workspace.focused_tab_mut())
        {
            tab.shell_visible = true;
            tab.shell_session_id = Some(session_id);
        }
        self.sync_active_shell_session();
    }

    pub fn hide_shell_pane(&mut self) {
        if let Some(tab) = self
            .chat_workspace
            .as_mut()
            .and_then(|workspace| workspace.focused_tab_mut())
        {
            tab.shell_visible = false;
        }
        self.sync_active_shell_session();
    }

    pub fn handle_shell_key(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        match key_event_to_shell_action(key) {
            ShellKeyAction::Hide => self.hide_shell_pane(),
            ShellKeyAction::Send(bytes) => {
                if let Some(shell) = self.active_shell_mut() {
                    shell.send(bytes);
                }
            }
            ShellKeyAction::Ignore => {}
        }
        false
    }

    pub fn send_shell_paste(&mut self, text: &str) {
        if let Some(shell) = self.active_shell_mut() {
            shell.send(text.as_bytes().to_vec());
        }
    }

    pub(super) fn sync_active_shell_session(&mut self) {
        self.active_shell_session = self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.shell_visible.then_some(tab.shell_session_id).flatten())
            .filter(|session_id| self.shell_sessions.contains_key(session_id));
    }

    fn active_shell_mut(&mut self) -> Option<&mut ShellSession> {
        let session_id = self.active_shell_session?;
        self.shell_sessions.get_mut(&session_id)
    }

    fn shell_session_id_for_open(&mut self) -> Option<Uuid> {
        let tab_id = self.chat_workspace.as_ref()?.focused_tab_id();
        let saved_session_id = self
            .chat_workspace
            .as_ref()
            .and_then(|workspace| workspace.tab(tab_id))
            .and_then(|tab| tab.session_id);

        if let Some(session_id) = saved_session_id {
            let old_shell_id = self
                .chat_workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(tab_id))
                .and_then(|tab| tab.shell_session_id.replace(session_id));
            if let Some(old_shell_id) = old_shell_id
                && old_shell_id != session_id
            {
                if let Some(shell) = self.shell_sessions.remove(&old_shell_id) {
                    self.shell_sessions.entry(session_id).or_insert(shell);
                }
                if self.active_shell_session == Some(old_shell_id) {
                    self.active_shell_session = Some(session_id);
                }
            }
            return Some(session_id);
        }

        let tab = self
            .chat_workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))?;
        Some(*tab.shell_session_id.get_or_insert_with(Uuid::now_v7))
    }
}
