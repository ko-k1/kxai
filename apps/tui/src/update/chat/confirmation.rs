use kxai_core::chat::ConfirmationAction;

use crate::model::chat::ChatModel;

pub(super) fn handle_confirmation_key(
    chat: &mut ChatModel,
    key: &crossterm::event::KeyEvent,
) -> bool {
    use crossterm::event::KeyCode;

    let in_ask_mode = chat
        .pending_confirmation
        .as_ref()
        .is_some_and(|pc| pc.ask_mode);

    if in_ask_mode {
        let pc = chat.pending_confirmation.as_mut().unwrap();
        match key.code {
            KeyCode::Esc => {
                pc.ask_mode = false;
                false
            }
            KeyCode::Enter => {
                let pc = chat.pending_confirmation.take().unwrap();
                let _ = pc
                    .response_tx
                    .send(ConfirmationAction::AskAgent(pc.ask_text));
                false
            }
            KeyCode::Char(c) => {
                pc.ask_text.push(c);
                false
            }
            KeyCode::Backspace => {
                pc.ask_text.pop();
                false
            }
            _ => false,
        }
    } else {
        match key.code {
            KeyCode::Esc => {
                let pc = chat.pending_confirmation.take().unwrap();
                let _ = pc.response_tx.send(ConfirmationAction::Deny);
                false
            }
            KeyCode::Enter => {
                let mut pc = chat.pending_confirmation.take().unwrap();
                match pc.selection {
                    0 => {
                        let _ = pc.response_tx.send(ConfirmationAction::AllowOnce);
                    }
                    1 => {
                        let _ = pc.response_tx.send(ConfirmationAction::AllowSession);
                    }
                    2 => {
                        crate::app::persist_allow_destructive(&pc.koteli_path);
                        let _ = pc.response_tx.send(ConfirmationAction::AllowDir);
                    }
                    3 => {
                        pc.ask_mode = true;
                        chat.pending_confirmation = Some(pc);
                        return false;
                    }
                    _ => {
                        let _ = pc.response_tx.send(ConfirmationAction::Deny);
                    }
                }
                false
            }
            KeyCode::Tab
            | KeyCode::Right
            | KeyCode::Down
            | KeyCode::Char('l')
            | KeyCode::Char('j') => {
                let pc = chat.pending_confirmation.as_mut().unwrap();
                pc.selection = (pc.selection + 1) % 5;
                false
            }
            KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Up
            | KeyCode::Char('h')
            | KeyCode::Char('k') => {
                let pc = chat.pending_confirmation.as_mut().unwrap();
                pc.selection = (pc.selection + 4) % 5;
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{pending_confirmation_for_test, test_app, test_root};
    use super::*;

    #[test]
    fn confirmation_accepts_vim_button_navigation() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("confirm-vim");
        let mut app = test_app(&root);
        let _response_rx = pending_confirmation_for_test(&mut app);

        assert!(!handle_confirmation_key(
            app.chat_model.as_mut().unwrap(),
            &KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model
                .as_ref()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            1
        );

        assert!(!handle_confirmation_key(
            app.chat_model.as_mut().unwrap(),
            &KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model
                .as_ref()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            0
        );

        assert!(!handle_confirmation_key(
            app.chat_model.as_mut().unwrap(),
            &KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model
                .as_ref()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            4
        );

        let _ = std::fs::remove_dir_all(root);
    }
}
