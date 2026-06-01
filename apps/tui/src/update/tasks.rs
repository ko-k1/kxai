use crate::app::App;
use crate::model::Mode;

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    use Mode::*;

    let is_task_or_detail = matches!(app.mode, TaskList | TaskDetail(_) | Graph(_));
    if is_task_or_detail {
        match key.code {
            KeyCode::Char('g') | KeyCode::Char('G') => {
                let task_id = app.current_task_id();
                app.mode = Mode::Graph(task_id);
                return false;
            }
            _ => {}
        }
    }

    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return true;
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => true,

        KeyCode::Char('j') | KeyCode::Down => {
            if matches!(app.mode, Graph(_)) {
                app.tasks.graph.select_next();
            } else {
                app.tasks.select_next();
            }
            false
        }
        KeyCode::Char('k') | KeyCode::Up => {
            if matches!(app.mode, Graph(_)) {
                app.tasks.graph.select_prev();
            } else {
                app.tasks.select_prev();
            }
            false
        }
        KeyCode::Enter => {
            match app.mode {
                Graph(_) => {
                    app.tasks.graph.toggle_expand();
                }
                TaskList => {
                    if let Some(task) = app.tasks.selected_task()
                        && let Ok(id) = task.id.parse()
                    {
                        app.mode = Mode::TaskDetail(id);
                    }
                }
                _ => {}
            }
            false
        }
        KeyCode::Esc => {
            match app.mode {
                Graph(_) | TaskDetail(_) => {
                    app.mode = Mode::TaskList;
                }
                _ => {
                    app.mode = Mode::TaskList;
                }
            }
            false
        }
        KeyCode::Char('n') => {
            if !matches!(app.mode, Graph(_)) {
                app.submit.reset();
                app.mode = Mode::Submit;
            }
            false
        }
        KeyCode::Char('i') => {
            app.switch_to_chat();
            false
        }
        KeyCode::Char('r') => {
            app.daemon.refresh();
            false
        }
        KeyCode::Char('c') | KeyCode::Delete => {
            if let Some(id) = app.current_task_id() {
                app.daemon.cancel_task(&id);
            }
            false
        }
        KeyCode::Char('t') => {
            if let Some(id) = app.current_task_id() {
                app.daemon.retry_task(&id);
            }
            false
        }
        _ => false,
    }
}

pub fn on_mouse(app: &mut App, ev: &crossterm::event::MouseEvent) {
    use crossterm::event::MouseEventKind;
    match ev.kind {
        MouseEventKind::ScrollUp => app.tasks.select_prev(),
        MouseEventKind::ScrollDown => app.tasks.select_next(),
        _ => {}
    }
}
