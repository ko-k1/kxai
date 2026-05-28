use crate::app::App;
use crate::model::Mode;

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if key.modifiers == KeyModifiers::NONE {
                return true;
            }
            false
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => true,

        KeyCode::Char('j') | KeyCode::Down => {
            app.tasks.select_next();
            false
        }
        KeyCode::Char('k') | KeyCode::Up => {
            app.tasks.select_prev();
            false
        }
        KeyCode::Char('n') => {
            app.submit.reset();
            app.mode = Mode::Submit;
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
        KeyCode::Enter => {
            if app.mode == Mode::TaskList
                && let Some(task) = app.tasks.selected_task()
                && let Ok(id) = task.id.parse()
            {
                app.mode = Mode::TaskDetail(id);
            }
            false
        }
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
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

pub fn on_mouse(app: &mut App, kind: crossterm::event::MouseEventKind) {
    use crossterm::event::MouseEventKind;
    match kind {
        MouseEventKind::ScrollUp => app.tasks.select_prev(),
        MouseEventKind::ScrollDown => app.tasks.select_next(),
        _ => {}
    }
}
