use crate::app::App;
use crate::model::Mode;

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;
    match key.code {
        KeyCode::Esc => {
            app.submit.reset();
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            if app.submit.description.is_empty() {
                app.status_message = "Cannot submit: description is empty".into();
            } else {
                let desc = app.submit.description.clone();
                let targets = app.submit.targets.clone();
                app.submit.reset();
                app.daemon.submit_task(&desc, &targets);
                app.status_message = format!("Submitting task: {desc}");
            }
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Tab => {
            app.submit.toggle_focus();
            false
        }
        KeyCode::Backspace => {
            app.submit.pop_char();
            false
        }
        KeyCode::Char(c) => {
            app.submit.push_char(c);
            false
        }
        _ => false,
    }
}
