use crossterm::event::{KeyEvent, KeyEventKind, MouseEvent};

use crate::app::App;
use crate::model::Mode;
use crate::update;
use crate::update::reducer::{Action, dispatch};

/// Handle a key event. Returns `true` if the app should quit.
pub fn handle_key(key: KeyEvent, app: &mut App) -> bool {
    if key.kind == KeyEventKind::Release {
        return false;
    }

    if !app.connection.connected && app.mode == Mode::ManualConnect {
        return handle_manual_connect_key(key, app);
    }

    if !app.connection.connected && app.mode != Mode::Chat {
        return handle_disconnected_key(key, app);
    }

    match app.mode {
        Mode::Chat => update::chat::on_key(app, &key),
        Mode::Graph(_) => update::tasks::on_key(app, &key),
        _ => update::tasks::on_key(app, &key),
    }
}

fn handle_disconnected_key(key: KeyEvent, app: &mut App) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match key.code {
        // WHY: chat works offline, so esc leaves offline menus for chat.
        KeyCode::Esc => dispatch(app, Action::OpenChat),
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return dispatch(app, Action::Quit);
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => dispatch(app, Action::Quit),
        KeyCode::Char('r') | KeyCode::Char('R') => dispatch(app, Action::RetryConnection),
        KeyCode::Char('m') | KeyCode::Char('M') => dispatch(app, Action::OpenManualConnection),
        _ => false,
    }
}

fn handle_manual_connect_key(key: KeyEvent, app: &mut App) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return dispatch(app, Action::Quit);
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => dispatch(app, Action::Quit),
        KeyCode::Tab => dispatch(app, Action::ToggleManualField),
        KeyCode::Enter => dispatch(app, Action::ConnectManualPort),
        KeyCode::Char('p') => dispatch(app, Action::ConnectManualPath),
        KeyCode::Esc => dispatch(app, Action::BackToTasks),
        KeyCode::Backspace => dispatch(app, Action::ManualBackspace),
        KeyCode::Char(c) => dispatch(app, Action::ManualInsert(c)),
        _ => false,
    }
}

/// Handle a mouse event.
///
/// Returns whether the screen may have changed: `false` only for a pointer
/// move on the chat screen that changes no hover target.
pub fn handle_mouse(ev: MouseEvent, app: &mut App) -> bool {
    match app.mode {
        Mode::Chat if ev.kind == crossterm::event::MouseEventKind::Moved => {
            let before = update::chat::hover_targets(app);
            update::chat::on_mouse(app, &ev);
            update::chat::hover_targets(app) != before
        }
        Mode::Chat => {
            update::chat::on_mouse(app, &ev);
            true
        }
        _ => {
            update::tasks::on_mouse(app, &ev);
            true
        }
    }
}

/// Handle a paste event (bracketed paste).
pub fn handle_paste(text: &str, app: &mut App) {
    // Only chat takes pasted text.
    if app.mode != Mode::Chat {
        return;
    }
    let mut refresh_mentions = false;
    if app.overlay.preferences_open {
        // The preference overlay owns input while open.
    } else if app.shell_input_active() {
        app.send_shell_paste(text);
    } else if let Some(chat) = app.chat_model_mut() {
        if let Some(pc) = chat.pending_confirmation.as_mut() {
            if pc.ask_mode {
                pc.ask_text.push_str(text);
            }
        } else if chat.interactive_call_id.is_some() {
            // An interactive `bash` call owns the composer: a pasted answer
            // (often a password) goes to its one-line buffer, never into
            // the chat draft. Newlines are dropped; Enter sends the line.
            chat.interactive_buffer
                .extend(text.chars().filter(|c| !c.is_control()));
        } else if chat.show_session_picker {
            if chat.pending_session_delete.is_none() {
                if let Some(rename) = chat.session_rename.as_mut() {
                    rename.insert_text(text);
                } else {
                    chat.session_search
                        .push_str(&text.chars().filter(|c| !c.is_control()).collect::<String>());
                    chat.session_picker_selection = 0;
                }
            }
        } else if chat.show_agent_picker
            || chat.model_picker.is_some()
            || chat.login_pane.is_some()
            || chat.show_theme_picker
            || chat.show_help
            || chat.show_about
        {
            // Focused overlays consume paste rather than writing into hidden chat input.
        } else {
            refresh_mentions = chat.insert_str_at_cursor(text);
        }
    }
    if refresh_mentions {
        app.refresh_chat_mention_candidates();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn disconnected_client_returns_to_chat_with_esc() {
        let mut app = App::new_disconnected();
        // WHY: cover tasks -> chat via esc; boot default is already chat.
        app.mode = Mode::TaskList;

        assert!(!handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &mut app,
        ));

        assert!(matches!(app.mode, Mode::Chat));
        assert!(app.chat_model().is_some());

        // WHY: q quits from offline menus; the legacy `i` binding is removed.
        app.mode = Mode::TaskList;
        assert!(handle_key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &mut app,
        ));

        app.mode = Mode::TaskList;
        assert!(!handle_key(
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
            &mut app,
        ));
        assert!(matches!(app.mode, Mode::TaskList));
    }
}
