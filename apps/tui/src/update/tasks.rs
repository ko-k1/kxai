use crate::app::App;
use crate::model::Mode;
use crate::update::reducer::{Action, dispatch};

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    // The canvas and its pane take their keys first; typing in the pane never
    // reaches the task menu.
    if matches!(app.mode, Mode::Graph(_))
        && let Some(effects) = crate::update::graph::on_key(app, key)
    {
        return crate::update::reducer::run_effects(app, effects);
    }

    if matches!(
        app.mode,
        Mode::TaskList | Mode::TaskDetail(_) | Mode::Graph(_)
    ) && matches!(key.code, KeyCode::Char('g') | KeyCode::Char('G'))
    {
        return dispatch(app, Action::ToggleGraph);
    }

    match key.code {
        // WHY: Esc leaves any task menu for chat; `i` was removed as redundant.
        KeyCode::Esc => dispatch(app, Action::OpenChat),
        KeyCode::Char('q') | KeyCode::Char('Q') if key.modifiers == KeyModifiers::NONE => {
            dispatch(app, Action::Quit)
        }
        KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => dispatch(app, Action::Quit),
        KeyCode::Char('j') | KeyCode::Down => dispatch(app, Action::MoveNext),
        KeyCode::Char('k') | KeyCode::Up => dispatch(app, Action::MovePrevious),
        KeyCode::Enter => dispatch(app, Action::ActivateSelection),
        KeyCode::Char('n') => dispatch(app, Action::OpenSubmit),
        KeyCode::Char('r') => dispatch(app, Action::RefreshTasks),
        KeyCode::Char('c') | KeyCode::Delete => dispatch(app, Action::CancelCurrentTask),
        KeyCode::Char('t') => dispatch(app, Action::RetryCurrentTask),
        _ => false,
    }
}

pub fn on_mouse(app: &mut App, event: &crossterm::event::MouseEvent) {
    use crossterm::event::MouseEventKind;

    if matches!(app.mode, Mode::Graph(_)) {
        let effects = crate::update::graph::on_mouse(app, event);
        crate::update::reducer::run_effects(app, effects);
        return;
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn esc_returns_to_chat_and_q_quits_while_legacy_i_is_inert() {
        let mut app = App::new_disconnected();
        // WHY: chat is the start page; Esc leaves each task menu for chat.
        for mode in [
            Mode::TaskList,
            Mode::TaskDetail(koteli_shared::id::TaskId::new()),
            Mode::Graph(crate::model::graph::GraphScope::All),
        ] {
            app.mode = mode;
            assert!(!on_key(&mut app, &key(KeyCode::Esc)));
            assert!(matches!(app.mode, Mode::Chat));
            assert!(app.chat_model().is_some());
        }

        // WHY: q quits from task menus; Ctrl+C still quits.
        app.mode = Mode::TaskList;
        assert!(on_key(&mut app, &key(KeyCode::Char('q'))));
        app.mode = Mode::Graph(crate::model::graph::GraphScope::All);
        assert!(on_key(&mut app, &key(KeyCode::Char('Q'))));
        app.mode = Mode::TaskList;
        assert!(on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ));

        // WHY: the legacy `i` binding is removed; Esc is the way back.
        app.mode = Mode::TaskList;
        assert!(!on_key(&mut app, &key(KeyCode::Char('i'))));
        assert!(matches!(app.mode, Mode::TaskList));
    }
}
