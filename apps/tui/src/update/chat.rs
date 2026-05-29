use std::time::{Duration, Instant};

use crate::app::App;
use crate::model::chat::SLASH_COMMANDS;
use crate::model::Mode;

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => {
            app.mode = Mode::TaskList;
            return false;
        }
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
            false
        }
        KeyCode::Esc if chat.show_help => {
            chat.show_help = false;
            false
        }
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            use crossterm::event::KeyModifiers;
            if key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL) {
                chat.insert_at_cursor('\n');
                false
            } else if rapid_arrival {
                chat.insert_at_cursor('\n');
                if is_slash { chat.reset_slash_selection(); }
                false
            } else {
                chat.send();
                chat.should_exit
            }
        }
        KeyCode::Backspace => {
            chat.delete_before_cursor();
            if is_slash { chat.reset_slash_selection(); }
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
            let trimmed = chat.input.trim();
            let matching: Vec<&&str> = SLASH_COMMANDS.iter().filter(|c| c.starts_with(trimmed)).collect();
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
        KeyCode::Char(c) => {
            chat.insert_at_cursor(c);
            if is_slash { chat.reset_slash_selection(); }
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
    if matches!(ev.kind, MouseEventKind::Down(_)) && chat.show_help && chat.help_area.contains(ratatui::layout::Position::new(ev.column.into(), ev.row.into())) {
        chat.show_help = false;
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
