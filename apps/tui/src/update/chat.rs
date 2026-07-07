mod agent_picker;
mod confirmation;
mod session_picker;
mod shell_trigger;
mod slash;
#[cfg(test)]
mod test_support;

use std::time::{Duration, Instant};

use crate::app::App;
use crate::model::Mode;
use crate::model::chat::SLASH_COMMANDS;

use agent_picker::{handle_agent_picker_key, normal_chat_tab_agent};
use confirmation::handle_confirmation_key;
use session_picker::handle_session_picker_key;
use shell_trigger::{is_control_c_key, should_open_shell_from_key};
use slash::handle_slash_command;

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;

    if app.chat_model.is_none() {
        app.mode = Mode::TaskList;
        return false;
    }

    if app.shell_input_active() {
        return app.handle_shell_key(key);
    }

    if is_control_c_key(key) {
        return false;
    }

    let chat = app.chat_model.as_mut().unwrap();

    if chat.pending_confirmation.is_some() {
        return handle_confirmation_key(chat, key);
    }

    if should_open_shell_from_key(app, key) {
        app.open_shell_pane();
        return false;
    }

    if let Some(handled) = handle_session_picker_key(app, key) {
        return handled;
    }

    if let Some(handled) = handle_agent_picker_key(app, key) {
        return handled;
    }

    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return false,
    };
    let is_slash = chat.input.starts_with('/');

    // Detect paste: if Enter arrives within 50ms of the previous key event,
    // it's part of a paste — insert newline instead of sending.
    let now = Instant::now();
    let rapid_arrival = match chat.last_key_time {
        Some(t) => now.saturating_duration_since(t) < Duration::from_millis(50),
        None => false,
    };
    chat.last_key_time = Some(now);

    match key.code {
        KeyCode::F(1) => {
            chat.show_help = !chat.show_help;
            chat.show_session_picker = false;
            chat.show_agent_picker = false;
            false
        }
        KeyCode::Esc if chat.show_help => {
            chat.show_help = false;
            false
        }
        KeyCode::Esc if is_slash && chat.input.len() > 1 => {
            chat.input.truncate(1);
            chat.cursor = chat.cursor.min(1);
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc if is_slash => {
            chat.input.clear();
            chat.cursor = 0;
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc if chat.agent_busy && chat.is_interrupt_armed() => {
            chat.interrupt();
            false
        }
        KeyCode::Esc if chat.agent_busy => {
            chat.arm_interrupt();
            false
        }
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            use crossterm::event::KeyModifiers;
            if key
                .modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL)
            {
                chat.insert_at_cursor('\n');
                false
            } else if rapid_arrival {
                chat.insert_at_cursor('\n');
                if is_slash {
                    chat.reset_slash_selection();
                }
                false
            } else {
                // Extract input and clear chat, then drop borrow
                let (input_text, is_slash_cmd) = {
                    let input = chat.input.trim().to_string();
                    if input.is_empty() || (chat.agent_busy && !is_slash) {
                        return false;
                    }
                    let is_slash = input.starts_with('/');
                    chat.input.clear();
                    chat.cursor = 0;
                    if is_slash {
                        chat.reset_slash_selection();
                    }
                    (input, is_slash)
                };
                // chat borrow is dropped — can re-borrow app
                if is_slash_cmd {
                    handle_slash_command(app, &input_text)
                } else if let Some(c) = app.chat_model.as_mut() {
                    c.send(input_text);
                    false
                } else {
                    false
                }
            }
        }
        KeyCode::Backspace => {
            chat.delete_before_cursor();
            if is_slash {
                chat.reset_slash_selection();
            }
            false
        }
        KeyCode::Left => {
            chat.cursor_left();
            false
        }
        KeyCode::Right => {
            chat.cursor_right();
            false
        }
        KeyCode::Up if is_slash => {
            chat.slash_selection_up(chat.slash_cmd_count());
            false
        }
        KeyCode::Up => {
            if chat.input.is_empty() {
                chat.scroll_up();
            } else {
                let prev = chat.cursor;
                chat.cursor_up();
                if chat.cursor == prev {
                    if chat.cursor == 0 {
                        chat.history_up();
                    } else {
                        chat.cursor = 0;
                    }
                }
            }
            false
        }
        KeyCode::Down if is_slash => {
            chat.slash_selection_down(chat.slash_cmd_count());
            false
        }
        KeyCode::Down => {
            if chat.input.is_empty() {
                chat.scroll_down();
            } else {
                let prev = chat.cursor;
                chat.cursor_down();
                if chat.cursor == prev {
                    if chat.cursor == chat.input.len() {
                        chat.history_down();
                    } else {
                        chat.cursor = chat.input.len();
                    }
                }
            }
            false
        }
        KeyCode::PageUp => {
            chat.scroll_up();
            false
        }
        KeyCode::PageDown => {
            chat.scroll_down();
            false
        }
        KeyCode::Tab if is_slash => {
            let trimmed = chat.input.trim().to_string();
            let matching: Vec<&&str> = SLASH_COMMANDS
                .iter()
                .filter(|c| c.starts_with(&trimmed))
                .collect();
            let display: Vec<&&str> = if matching.is_empty() && trimmed.len() > 1 {
                SLASH_COMMANDS.iter().collect()
            } else {
                matching
            };
            let count = display.len();
            if count > 0 {
                let sel = chat.slash_selection.min(count.saturating_sub(1));
                chat.complete_to_selected(display[sel]);
            }
            false
        }
        KeyCode::Tab => {
            if let Some(next_agent) = normal_chat_tab_agent(chat) {
                app.switch_active_agent(next_agent);
            }
            false
        }
        KeyCode::Char(c) => {
            chat.insert_at_cursor(c);
            if is_slash {
                chat.reset_slash_selection();
            }
            false
        }
        _ => false,
    }
}

pub fn on_mouse(app: &mut App, ev: &crossterm::event::MouseEvent) {
    use crossterm::event::MouseEventKind;
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return,
    };
    let pos = ratatui::layout::Position::new(ev.column, ev.row);
    if matches!(ev.kind, MouseEventKind::Down(_)) && chat.show_help && chat.help_area.contains(pos)
    {
        chat.show_help = false;
        return;
    }
    if matches!(ev.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_))
        && chat.scrollbar_area.contains(pos)
        && chat.max_scroll > 0
    {
        let row = ev.row.saturating_sub(chat.scrollbar_area.y) as usize;
        let track_h = chat.scrollbar_area.height as usize;
        let new_scroll = row * chat.max_scroll / track_h;
        chat.scroll = new_scroll.min(chat.max_scroll);
        chat.auto_scroll = chat.scroll >= chat.max_scroll;
        return;
    }
    match ev.kind {
        MouseEventKind::ScrollUp => {
            chat.scroll_up();
        }
        MouseEventKind::ScrollDown => {
            chat.scroll_down();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{pending_confirmation_for_test, test_app, test_root};
    use super::*;

    use kxai_core::chat::ConfirmationAction;
    #[test]
    fn confirmation_consumes_navigation_before_picker_and_slash_state() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("confirm-priority");
        let mut app = test_app(&root);
        let mut response_rx = pending_confirmation_for_test(&mut app);
        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
            chat.slash_selection = 0;
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
        ));
        {
            let chat = app.chat_model.as_ref().unwrap();
            assert_eq!(chat.pending_confirmation.as_ref().unwrap().selection, 1);
            assert_eq!(chat.session_picker_selection, 0);
            assert_eq!(chat.slash_selection, 0);
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model
                .as_ref()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            2
        );

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        assert!(
            app.chat_model
                .as_ref()
                .unwrap()
                .pending_confirmation
                .is_none()
        );
        assert!(app.chat_model.as_ref().unwrap().show_session_picker);
        assert!(matches!(
            response_rx.try_recv(),
            Ok(ConfirmationAction::Deny)
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn shell_input_pauses_while_confirmation_is_pending_and_resumes_afterward() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-confirm-priority");
        let mut app = test_app(&root);
        app.open_shell_pane();
        assert!(app.shell_pane_visible());
        assert!(app.shell_input_active());

        let mut response_rx = pending_confirmation_for_test(&mut app);
        assert!(!app.shell_input_active());

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        ));
        assert!(app.shell_pane_visible());
        assert!(
            app.chat_model
                .as_ref()
                .unwrap()
                .pending_confirmation
                .is_some()
        );

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        assert!(matches!(
            response_rx.try_recv(),
            Ok(ConfirmationAction::Deny)
        ));
        assert!(app.shell_input_active());

        app.send_shell_paste("exit\n");
        app.hide_shell_pane();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opening_shell_on_blank_chat_does_not_create_session() {
        let root = test_root("shell-no-placeholder");
        let mut app = test_app(&root);

        app.open_shell_pane();

        assert_eq!(app.session_store.current_id, None);
        assert!(app.session_store.sessions.is_empty());
        assert!(app.active_shell_session.is_some());
        assert_eq!(app.shell_sessions.len(), 1);

        app.send_shell_paste("exit\n");
        app.hide_shell_pane();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn first_message_after_transient_shell_rebinds_shell_to_saved_session() {
        let root = test_root("shell-rebind");
        let mut app = test_app(&root);

        app.open_shell_pane();
        let transient_id = app.active_shell_session.expect("shell opens");

        app.chat_model
            .as_mut()
            .unwrap()
            .send("first saved message".into());
        app.sync_chat_session();

        let session_id = app
            .session_store
            .current_id
            .expect("first message creates session");
        assert_ne!(session_id, transient_id);
        assert_eq!(app.active_shell_session, Some(session_id));
        assert!(app.shell_sessions.contains_key(&session_id));
        assert!(!app.shell_sessions.contains_key(&transient_id));
        assert_eq!(app.session_store.sessions.len(), 1);

        app.send_shell_paste("exit\n");
        app.hide_shell_pane();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn token_only_dirty_state_does_not_create_session() {
        let root = test_root("token-only-no-placeholder");
        let mut app = test_app(&root);

        app.chat_model.as_mut().unwrap().token_usage = 42;
        app.sync_chat_session();

        assert_eq!(app.session_store.current_id, None);
        assert!(app.session_store.sessions.is_empty());
        assert!(!app.chat_model.as_ref().unwrap().session_token_needs_sync());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn chat_ctrl_c_is_consumed_without_quitting_or_editing_input() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("ctrl-c-noop");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.input = "draft".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ));

        let chat = app.chat_model.as_ref().unwrap();
        assert!(matches!(app.mode, Mode::Chat));
        assert_eq!(chat.input, "draft");
        assert_eq!(chat.cursor, "draft".len());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_slash_command_without_rotating_agent() {
        use crate::model::chat::AgentType;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.current_agent = AgentType::Ask;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model.as_ref().unwrap();
        assert_eq!(chat.input, "/agent");
        assert_eq!(chat.cursor, "/agent".len());
        assert_eq!(chat.current_agent, AgentType::Ask);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_slash_command_while_agent_busy() {
        use crate::model::chat::AgentType;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab-busy");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.agent_busy = true;
            chat.current_agent = AgentType::Ask;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model.as_ref().unwrap();
        assert!(chat.agent_busy);
        assert_eq!(chat.input, "/agent");
        assert_eq!(chat.cursor, "/agent".len());
        assert_eq!(chat.current_agent, AgentType::Ask);

        let _ = std::fs::remove_dir_all(root);
    }
}
