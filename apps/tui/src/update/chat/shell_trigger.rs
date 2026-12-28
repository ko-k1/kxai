use crate::app::App;

pub(super) fn is_control_c_key(key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        && key.modifiers.contains(KeyModifiers::CONTROL)
}

/// The key that leaves the TUI from the chat, whatever is open on it.
pub(super) fn is_control_q_key(key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q'))
        && key.modifiers.contains(KeyModifiers::CONTROL)
}

pub(super) fn should_open_shell_from_key(app: &App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    let KeyCode::Char('!') = key.code else {
        return false;
    };
    let disallowed_modifiers = KeyModifiers::CONTROL
        | KeyModifiers::ALT
        | KeyModifiers::SUPER
        | KeyModifiers::HYPER
        | KeyModifiers::META;
    if key.modifiers.intersects(disallowed_modifiers) {
        return false;
    }

    app.chat_model().is_some_and(|chat| {
        chat.input.is_empty()
            && chat.cursor == 0
            && chat.pending_confirmation.is_none()
            && !chat.show_help
            && !chat.show_agent_picker
            && chat.model_picker.is_none()
            && !chat.show_theme_picker
            && !chat.show_session_picker
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{pending_confirmation_for_test, test_app, test_root};
    use super::*;

    #[test]
    fn bang_shell_trigger_is_blocked_by_confirmation() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-trigger-confirmation");
        let mut app = test_app(&root);
        let _response_rx = pending_confirmation_for_test(&mut app);

        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('!'), KeyModifiers::SHIFT)
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bang_is_the_only_empty_input_shell_trigger() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-trigger");
        let app = test_app(&root);

        assert!(should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('!'), KeyModifiers::SHIFT)
        ));
        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('$'), KeyModifiers::SHIFT)
        ));
        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('!'), KeyModifiers::CONTROL)
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bang_shell_trigger_allows_busy_agent() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-trigger-busy");
        let mut app = test_app(&root);
        app.chat_model_mut().unwrap().agent_busy = true;

        assert!(should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('!'), KeyModifiers::SHIFT)
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bang_shell_trigger_requires_normal_empty_chat_input() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-trigger-non-empty");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.input = "echo ".into();
            chat.cursor = chat.input.len();
        }

        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('!'), KeyModifiers::SHIFT)
        ));

        {
            let chat = app.chat_model_mut().unwrap();
            chat.input.clear();
            chat.cursor = 0;
            chat.show_help = true;
        }
        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('!'), KeyModifiers::SHIFT)
        ));

        let _ = std::fs::remove_dir_all(root);
    }
}
