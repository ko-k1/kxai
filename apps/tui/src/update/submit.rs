use crate::app::App;
use crate::update::reducer::{Action, dispatch};

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;

    let action = match key.code {
        KeyCode::Esc => Action::BackToTasks,
        KeyCode::Enter => Action::SubmitCurrent,
        KeyCode::Tab => Action::ToggleSubmitField,
        KeyCode::Backspace => Action::SubmitBackspace,
        KeyCode::Char(character) => Action::SubmitInsert(character),
        _ => return false,
    };
    dispatch(app, action)
}
