use crate::app::App;
use crate::model::Mode;
use crate::update::reducer::{Action, dispatch};

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    if matches!(
        app.mode,
        Mode::TaskList | Mode::TaskDetail(_) | Mode::Graph(_)
    ) && matches!(key.code, KeyCode::Char('g') | KeyCode::Char('G'))
    {
        return dispatch(app, Action::ToggleGraph);
    }

    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') if key.modifiers == KeyModifiers::NONE => {
            dispatch(app, Action::Quit)
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => dispatch(app, Action::Quit),
        KeyCode::Char('j') | KeyCode::Down => dispatch(app, Action::MoveNext),
        KeyCode::Char('k') | KeyCode::Up => dispatch(app, Action::MovePrevious),
        KeyCode::Enter => dispatch(app, Action::ActivateSelection),
        KeyCode::Esc => dispatch(app, Action::BackToTasks),
        KeyCode::Char('n') => dispatch(app, Action::OpenSubmit),
        KeyCode::Char('i') => dispatch(app, Action::OpenChat),
        KeyCode::Char('r') => dispatch(app, Action::RefreshTasks),
        KeyCode::Char('c') | KeyCode::Delete => dispatch(app, Action::CancelCurrentTask),
        KeyCode::Char('t') => dispatch(app, Action::RetryCurrentTask),
        _ => false,
    }
}

pub fn on_mouse(app: &mut App, event: &crossterm::event::MouseEvent) {
    use crossterm::event::MouseEventKind;

    match event.kind {
        MouseEventKind::ScrollUp => {
            dispatch(app, Action::MovePrevious);
        }
        MouseEventKind::ScrollDown => {
            dispatch(app, Action::MoveNext);
        }
        _ => {}
    }
}
