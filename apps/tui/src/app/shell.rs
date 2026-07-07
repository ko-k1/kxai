use std::path::Path;

use crate::model::Mode;
use crate::shell::{ShellKeyAction, ShellSession, key_event_to_shell_action};
use uuid::Uuid;

use super::App;
impl App {
    pub fn shell_pane_visible(&self) -> bool {
        self.active_shell_session
            .is_some_and(|session_id| self.shell_sessions.contains_key(&session_id))
    }

    pub fn shell_input_active(&self) -> bool {
        if self.mode != Mode::Chat || !self.shell_pane_visible() {
            return false;
        }

        self.chat_model.as_ref().is_some_and(|chat| {
            chat.pending_confirmation.is_none()
                && !chat.show_help
                && !chat.show_agent_picker
                && !chat.show_session_picker
        })
    }

    pub fn open_shell_pane(&mut self) {
        self.sync_chat_session();

        if self.chat_model.is_none() {
            return;
        }
        let session_id = self.shell_session_id_for_open();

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
                    if let Some(chat) = self.chat_model.as_mut() {
                        chat.notify_error(format!("Failed to open shell: {err}"));
                    }
                    return;
                }
            }
        }

        if let Some(chat) = self.chat_model.as_mut() {
            chat.input.clear();
            chat.cursor = 0;
        }
        self.active_shell_session = Some(session_id);
    }

    pub fn hide_shell_pane(&mut self) {
        self.active_shell_session = None;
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

    fn active_shell_mut(&mut self) -> Option<&mut ShellSession> {
        let session_id = self.active_shell_session?;
        self.shell_sessions.get_mut(&session_id)
    }

    fn shell_session_id_for_open(&mut self) -> Uuid {
        if let Some(session_id) = self.session_store.current_id {
            self.rebind_transient_shell_to_session(session_id);
            return session_id;
        }

        *self
            .transient_shell_session
            .get_or_insert_with(Uuid::now_v7)
    }

    pub(super) fn rebind_transient_shell_to_session(&mut self, session_id: Uuid) {
        let Some(transient_id) = self.transient_shell_session.take() else {
            return;
        };
        if transient_id == session_id {
            return;
        }
        if let Some(shell) = self.shell_sessions.remove(&transient_id) {
            self.shell_sessions.entry(session_id).or_insert(shell);
        }
        if self.active_shell_session == Some(transient_id) {
            self.active_shell_session = Some(session_id);
        }
    }

    pub(super) fn discard_transient_shell_session(&mut self) {
        let Some(transient_id) = self.transient_shell_session.take() else {
            return;
        };
        self.shell_sessions.remove(&transient_id);
        if self.active_shell_session == Some(transient_id) {
            self.active_shell_session = None;
        }
    }
}
