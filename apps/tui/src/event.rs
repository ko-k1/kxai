use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Mode};

/// Handle a key event. Returns `true` if the app should quit.
pub fn handle_key(key: KeyEvent, app: &mut App) -> bool {
    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return true;
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => return true,

        // Navigation
        KeyCode::Char('j') | KeyCode::Down => {
            app.select_next();
            false
        }
        KeyCode::Char('k') | KeyCode::Up => {
            app.select_prev();
            false
        }

        // Refresh
        KeyCode::Char('r') => {
            app.refresh();
            false
        }

        // Enter -> task detail
        KeyCode::Enter => {
            if app.mode == Mode::TaskList {
                if let Some(task) = app.selected_task() {
                    if let Ok(id) = task.id.parse() {
                        app.mode = Mode::TaskDetail(id);
                    }
                }
            }
            false
        }

        // Escape -> back to list
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }

        // Cancel task
        KeyCode::Char('c') | KeyCode::Delete => {
            app.cancel_selected();
            false
        }

        // Retry task
        KeyCode::Char('t') => {
            app.retry_selected();
            false
        }

        // Tab -> cycle submit (todo)
        KeyCode::Tab => {
            false
        }

        _ => false,
    }
}
