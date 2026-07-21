use crossterm::event::{KeyEvent, KeyEventKind, MouseEvent};

use crate::app::App;
use crate::model::{ManualConnectField, Mode};
use crate::update;

/// Handle a key event. Returns `true` if the app should quit.
pub fn handle_key(key: KeyEvent, app: &mut App) -> bool {
    if key.kind == KeyEventKind::Release {
        return false;
    }

    if !app.connected && app.mode == Mode::ManualConnect {
        return handle_manual_connect_key(key, app);
    }

    if !app.connected && app.mode != Mode::Chat {
        return handle_disconnected_key(key, app);
    }

    match app.mode {
        Mode::Submit => update::submit::on_key(app, &key),
        Mode::Chat => update::chat::on_key(app, &key),
        Mode::Graph(_) => update::tasks::on_key(app, &key),
        _ => update::tasks::on_key(app, &key),
    }
}

fn handle_disconnected_key(key: KeyEvent, app: &mut App) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return true;
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => true,
        KeyCode::Char('r') | KeyCode::Char('R') => {
            app.retry_connect_default();
            false
        }
        KeyCode::Char('m') | KeyCode::Char('M') => {
            app.mode = Mode::ManualConnect;
            false
        }
        KeyCode::Char('i') | KeyCode::Char('I') => {
            app.switch_to_chat();
            false
        }
        _ => false,
    }
}

fn handle_manual_connect_key(key: KeyEvent, app: &mut App) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return true;
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => true,
        KeyCode::Tab => {
            app.manual_focus = match app.manual_focus {
                ManualConnectField::Port => ManualConnectField::FilePath,
                ManualConnectField::FilePath => ManualConnectField::Port,
            };
            false
        }
        KeyCode::Enter => {
            let port: u16 = app.manual_port.trim().parse().unwrap_or(0);
            if port > 0 {
                app.retry_connect_with_port(port);
            }
            false
        }
        KeyCode::Char('p') => {
            let path = app.manual_path.trim().to_string();
            if !path.is_empty() {
                app.retry_connect_with_path(&path);
            }
            false
        }
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Backspace => {
            match app.manual_focus {
                ManualConnectField::Port => {
                    app.manual_port.pop();
                }
                ManualConnectField::FilePath => {
                    app.manual_path.pop();
                }
            }
            false
        }
        KeyCode::Char(c) => {
            match app.manual_focus {
                ManualConnectField::Port => {
                    if c.is_ascii_digit() {
                        app.manual_port.push(c);
                    }
                }
                ManualConnectField::FilePath => {
                    app.manual_path.push(c);
                }
            }
            false
        }
        _ => false,
    }
}

/// Handle a mouse event.
pub fn handle_mouse(ev: MouseEvent, app: &mut App) {
    match app.mode {
        Mode::Chat => update::chat::on_mouse(app, &ev),
        _ => update::tasks::on_mouse(app, &ev),
    }
}

/// Handle a paste event (bracketed paste).
pub fn handle_paste(text: &str, app: &mut App) {
    match app.mode {
        Mode::Chat => {
            let mut refresh_mentions = false;
            if app.statusbar_preferences_open {
                // The preference overlay owns input while open.
            } else if app.shell_input_active() {
                app.send_shell_paste(text);
            } else if let Some(chat) = app.chat_model_mut() {
                if let Some(pc) = chat.pending_confirmation.as_mut() {
                    if pc.ask_mode {
                        pc.ask_text.push_str(text);
                    }
                } else if chat.show_session_picker {
                    if chat.pending_session_delete.is_none() {
                        chat.session_search.push_str(
                            &text.chars().filter(|c| !c.is_control()).collect::<String>(),
                        );
                        chat.session_picker_selection = 0;
                    }
                } else if chat.show_agent_picker || chat.show_theme_picker || chat.show_help {
                    // Focused overlays consume paste rather than writing into hidden chat input.
                } else {
                    refresh_mentions = chat.insert_str_at_cursor(text);
                }
            }
            if refresh_mentions {
                app.refresh_chat_mention_candidates();
            }
        }
        Mode::Submit => {
            app.submit.push_str(text);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn disconnected_client_can_open_chat() {
        let mut app = App::new_disconnected();

        assert!(!handle_key(
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
            &mut app,
        ));

        assert!(matches!(app.mode, Mode::Chat));
        assert!(app.chat_model().is_some());
    }
}
