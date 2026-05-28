use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};

use crate::app::{App, FocusField, Mode};

/// Handle a key event. Returns `true` if the app should quit.
pub fn handle_key(key: KeyEvent, app: &mut App) -> bool {
    if key.kind == KeyEventKind::Release {
        return false;
    }
    match app.mode {
        Mode::Submit => handle_submit_key(key, app),
        Mode::Chat => handle_chat_key(key, app),
        _ => handle_task_key(key, app),
    }
}

fn handle_task_key(key: KeyEvent, app: &mut App) -> bool {
    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return true;
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => true,

        // Navigation
        KeyCode::Char('j') | KeyCode::Down => {
            app.select_next();
            false
        }
        KeyCode::Char('k') | KeyCode::Up => {
            app.select_prev();
            false
        }

        // New task
        KeyCode::Char('n') => {
            app.reset_form();
            app.mode = Mode::Submit;
            false
        }

        // Chat mode
        KeyCode::Char('i') => {
            app.switch_to_chat();
            false
        }

        // Refresh
        KeyCode::Char('r') => {
            app.refresh();
            false
        }

        // Enter -> task detail
        KeyCode::Enter => {
            if app.mode == Mode::TaskList
                && let Some(task) = app.selected_task()
                && let Ok(id) = task.id.parse()
            {
                app.mode = Mode::TaskDetail(id);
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

        _ => false,
    }
}

fn handle_submit_key(key: KeyEvent, app: &mut App) -> bool {
    match key.code {
        KeyCode::Esc => {
            app.reset_form();
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            app.submit_task_to_daemon();
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Tab => {
            app.focus_field = match app.focus_field {
                FocusField::Description => FocusField::Targets,
                FocusField::Targets => FocusField::Description,
            };
            false
        }
        KeyCode::Backspace => {
            match app.focus_field {
                FocusField::Description => {
                    app.description.pop();
                }
                FocusField::Targets => {
                    app.targets.pop();
                }
            }
            false
        }
        KeyCode::Char(c) => {
            match app.focus_field {
                FocusField::Description => app.description.push(c),
                FocusField::Targets => app.targets.push(c),
            }
            false
        }
        _ => false,
    }
}

fn handle_chat_key(key: KeyEvent, app: &mut App) -> bool {
    let chat = match app.chat_ui.as_mut() {
        Some(c) => c,
        None => {
            app.mode = Mode::TaskList;
            return false;
        }
    };

    match key.code {
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            chat.send();
            chat.should_exit
        }
        KeyCode::Backspace => {
            chat.input.pop();
            false
        }
        KeyCode::Up => {
            chat.history_up();
            false
        }
        KeyCode::Down => {
            chat.history_down();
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
        KeyCode::Char(c) => {
            chat.input.push(c);
            false
        }
        _ => false,
    }
}

pub fn handle_mouse(kind: MouseEventKind, app: &mut App) -> bool {
    match app.mode {
        Mode::Chat => handle_chat_mouse(kind, app),
        _ => handle_task_mouse(kind, app),
    }
}

fn handle_chat_mouse(kind: MouseEventKind, app: &mut App) -> bool {
    let chat = match app.chat_ui.as_mut() {
        Some(c) => c,
        None => return false,
    };
    match kind {
        MouseEventKind::ScrollUp => {
            chat.scroll_up();
            false
        }
        MouseEventKind::ScrollDown => {
            chat.scroll_down();
            false
        }
        _ => false,
    }
}

fn handle_task_mouse(kind: MouseEventKind, app: &mut App) -> bool {
    match kind {
        MouseEventKind::ScrollUp => {
            app.select_prev();
            false
        }
        MouseEventKind::ScrollDown => {
            app.select_next();
            false
        }
        _ => false,
    }
}
