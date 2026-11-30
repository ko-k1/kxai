use std::path::Path;

use crate::model::Mode;
use crate::model::chat::ChatRegion;
use crate::shell::{ShellKeyAction, ShellSession, key_event_to_shell_action};
use uuid::Uuid;

use super::App;
impl App {
    /// Whether the bottom terminal pane is shown. It shows the focused
    /// tab's shell, or a prompt to start one.
    pub fn shell_pane_visible(&self) -> bool {
        self.chat
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.ide.terminal_visible)
    }

    /// Whether keys and pastes go to the terminal pane: it is shown and
    /// focused, and no confirmation or overlay owns input.
    pub fn shell_input_active(&self) -> bool {
        if self.mode != Mode::Chat
            || !self
                .chat
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.ide.focus() == ChatRegion::Terminal)
        {
            return false;
        }

        self.chat_model().is_some_and(|chat| {
            chat.pending_confirmation.is_none()
                && !chat.show_help
                && !chat.show_agent_picker
                && chat.model_picker.is_none()
                && chat.login_pane.is_none()
                && !chat.show_theme_picker
                && !chat.show_session_picker
        })
    }

    pub(crate) fn active_shell_output_generation(&self) -> Option<u64> {
        let session_id = self.shell.active_session?;
        self.shell
            .sessions
            .get(&session_id)
            .map(ShellSession::output_generation)
    }

    pub(crate) fn active_shell_is_alive(&self) -> bool {
        self.shell
            .active_session
            .and_then(|session_id| self.shell.sessions.get(&session_id))
            .is_some_and(ShellSession::is_alive)
    }

    /// Show the terminal pane and focus it, starting the focused tab's shell
    /// when it has none or the last one exited.
    pub fn open_shell_pane(&mut self) {
        self.sync_chat_session();

        if self.chat.workspace.is_none() {
            return;
        }
        let Some(session_id) = self.shell_session_id_for_open() else {
            return;
        };

        let should_restart = self
            .shell
            .sessions
            .get(&session_id)
            .is_none_or(|shell| !shell.is_alive());
        if should_restart {
            match ShellSession::new(Path::new(&self.session.current_dir)) {
                Ok(shell) => {
                    self.shell.sessions.insert(session_id, shell);
                }
                Err(err) => {
                    if let Some(chat) = self.chat_model_mut() {
                        chat.notify_error(format!("Failed to open shell: {err}"));
                    }
                    return;
                }
            }
        }

        if let Some(workspace) = self.chat.workspace.as_mut() {
            if let Some(tab) = workspace.focused_tab_mut() {
                tab.shell_session_id = Some(session_id);
            }
            workspace.ide.show_terminal();
        }
        self.sync_active_shell_session();
    }

    /// Hide the terminal pane; its shells keep running and `!` brings it
    /// back.
    pub fn hide_shell_pane(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.ide.hide_terminal();
        }
        self.sync_active_shell_session();
    }

    /// A key while the terminal pane has focus. Without a running shell
    /// (a tab that never opened one, or one that exited) Enter starts one.
    pub fn handle_shell_key(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        let action = key_event_to_shell_action(key);
        if !self.active_shell_is_alive() {
            match action {
                ShellKeyAction::Hide => self.hide_shell_pane(),
                _ if key.code == crossterm::event::KeyCode::Enter => self.open_shell_pane(),
                _ => {}
            }
            return false;
        }
        match action {
            ShellKeyAction::Hide => self.hide_shell_pane(),
            ShellKeyAction::Send(bytes) => self.send_active_shell(bytes),
            ShellKeyAction::Ignore => {}
        }
        false
    }

    pub fn send_shell_paste(&mut self, text: &str) {
        self.send_active_shell(text.as_bytes().to_vec());
    }

    fn send_active_shell(&mut self, bytes: Vec<u8>) {
        let queue_full = self
            .active_shell_mut()
            .is_some_and(|shell| !shell.send(bytes));
        if queue_full {
            self.notify_focused_chat("Shell input queue is full; input was not sent.");
        }
    }

    pub(super) fn sync_active_shell_session(&mut self) {
        self.shell.active_session = self
            .chat
            .workspace
            .as_ref()
            .filter(|workspace| workspace.ide.terminal_visible)
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.shell_session_id)
            .filter(|session_id| self.shell.sessions.contains_key(session_id));
    }

    fn active_shell_mut(&mut self) -> Option<&mut ShellSession> {
        let session_id = self.shell.active_session?;
        self.shell.sessions.get_mut(&session_id)
    }

    fn shell_session_id_for_open(&mut self) -> Option<Uuid> {
        let tab_id = self.chat.workspace.as_ref()?.focused_tab_id();
        let saved_session_id = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab(tab_id))
            .and_then(|tab| tab.session_id);

        if let Some(session_id) = saved_session_id {
            let old_shell_id = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(tab_id))
                .and_then(|tab| tab.shell_session_id.replace(session_id));
            if let Some(old_shell_id) = old_shell_id
                && old_shell_id != session_id
            {
                if let Some(shell) = self.shell.sessions.remove(&old_shell_id) {
                    self.shell.sessions.entry(session_id).or_insert(shell);
                }
                if self.shell.active_session == Some(old_shell_id) {
                    self.shell.active_session = Some(session_id);
                }
            }
            return Some(session_id);
        }

        let tab = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))?;
        Some(*tab.shell_session_id.get_or_insert_with(Uuid::now_v7))
    }
}
