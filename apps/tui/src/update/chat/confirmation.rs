use koteli_core::chat::ConfirmationAction;

use crate::model::chat::ChatModel;

/// Answer the open prompt from `key`; returns `true` to quit the app.
pub(super) fn handle_confirmation_key(
    chat: &mut ChatModel,
    key: &crossterm::event::KeyEvent,
) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    // WHY a quit key here: every other key answers the prompt, so without
    // one the TUI could not be left while a prompt waits. The prompt stays
    // unanswered: its answer channel drops, which sends nothing, and the
    // daemon keeps it for another client or the unattended wait (ADR-0015).
    if matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q'))
        && key.modifiers.contains(KeyModifiers::CONTROL)
    {
        return true;
    }

    let in_ask_mode = chat
        .pending_confirmation
        .as_ref()
        .is_some_and(|pc| pc.ask_mode);
    let question = chat
        .pending_confirmation
        .as_ref()
        .is_some_and(|pc| pc.is_question());

    if in_ask_mode {
        let pc = chat.pending_confirmation.as_mut().unwrap();
        match key.code {
            // A question has no buttons to go back to: Esc declines it.
            KeyCode::Esc if question => {
                let pc = chat.take_confirmation().unwrap();
                let _ = pc.response_tx.send(ConfirmationAction::Deny);
                false
            }
            KeyCode::Esc => {
                pc.ask_mode = false;
                false
            }
            // WHY a blank answer declines: as `koteli-cli` does, so an
            // accidental Enter never sends the worker an empty answer.
            KeyCode::Enter if question && pc.ask_text.trim().is_empty() => {
                let pc = chat.take_confirmation().unwrap();
                let _ = pc.response_tx.send(ConfirmationAction::Deny);
                false
            }
            KeyCode::Enter => {
                let pc = chat.take_confirmation().unwrap();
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
                let pc = chat.take_confirmation().unwrap();
                let _ = pc.response_tx.send(ConfirmationAction::Deny);
                false
            }
            KeyCode::Enter => {
                let mut pc = chat.take_confirmation().unwrap();
                match pc.selection {
                    0 => {
                        let _ = pc.response_tx.send(ConfirmationAction::AllowOnce);
                    }
                    1 => {
                        let _ = pc.response_tx.send(ConfirmationAction::AllowSession);
                    }
                    2 => {
                        let koteli_path = chat.project_root.join(".koteli");
                        crate::app::persist_allow_destructive(&koteli_path);
                        let _ = pc.response_tx.send(ConfirmationAction::AllowDir);
                    }
                    3 => {
                        pc.ask_mode = true;
                        // WHY: still the same prompt, so still a wait.
                        chat.set_waiting(&pc.id, true);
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
            app.chat_model_mut().unwrap(),
            &KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            1
        );

        assert!(!handle_confirmation_key(
            app.chat_model_mut().unwrap(),
            &KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            0
        );

        assert!(!handle_confirmation_key(
            app.chat_model_mut().unwrap(),
            &KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            4
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// Moving the choice slides its tint from the button it left, in the
    /// frame the key asks for; typing an answer has no buttons to slide.
    #[test]
    fn moving_the_choice_starts_its_slide_from_the_button_it_left() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = test_root("confirm-slide");
        let mut app = test_app(&root);
        let _response_rx = pending_confirmation_for_test(&mut app);
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let slide = |app: &crate::app::App| {
            app.render
                .chat_panes
                .get(&tab)
                .and_then(|pane| pane.motion.choice_slide)
                .map(|(from, motion)| (from, motion.is_running()))
        };

        assert!(!crate::update::chat::on_key(
            &mut app,
            &key(KeyCode::Char('l'))
        ));
        assert_eq!(slide(&app), Some((0, true)));
        assert!(!crate::update::chat::on_key(
            &mut app,
            &key(KeyCode::Char('l'))
        ));
        assert_eq!(slide(&app), Some((1, true)), "from where it just was");

        app.render.chat_panes.get_mut(&tab).unwrap().motion = Default::default();
        app.chat_model_mut()
            .unwrap()
            .pending_confirmation
            .as_mut()
            .unwrap()
            .ask_mode = true;
        assert!(!crate::update::chat::on_key(
            &mut app,
            &key(KeyCode::Char('l'))
        ));
        assert_eq!(slide(&app), None, "typing moves no choice");

        let _ = std::fs::remove_dir_all(root);
    }

    fn press(app: &mut crate::app::App, code: crossterm::event::KeyCode) -> bool {
        use crossterm::event::{KeyEvent, KeyModifiers};
        handle_confirmation_key(
            app.chat_model_mut().unwrap(),
            &KeyEvent::new(code, KeyModifiers::NONE),
        )
    }

    fn ask_human(app: &mut crate::app::App) {
        let pc = app
            .chat_model_mut()
            .unwrap()
            .pending_confirmation
            .as_mut()
            .unwrap();
        pc.name = "ask_human".into();
        pc.ask_mode = true;
    }

    /// A worker's question takes typed text as its answer; Enter alone and
    /// Esc decline it.
    #[test]
    fn a_question_is_answered_in_text_or_declined() {
        use crossterm::event::KeyCode;
        let root = test_root("confirm-question");

        let mut app = test_app(&root);
        let mut answer = pending_confirmation_for_test(&mut app);
        ask_human(&mut app);
        for ch in "seconds".chars() {
            assert!(!press(&mut app, KeyCode::Char(ch)));
        }
        assert!(!press(&mut app, KeyCode::Enter));
        assert!(matches!(
            answer.try_recv(),
            Ok(ConfirmationAction::AskAgent(text)) if text == "seconds"
        ));

        for decline in [KeyCode::Enter, KeyCode::Esc] {
            let mut answer = pending_confirmation_for_test(&mut app);
            ask_human(&mut app);
            assert!(!press(&mut app, decline));
            assert!(
                matches!(answer.try_recv(), Ok(ConfirmationAction::Deny)),
                "{decline:?} declines"
            );
            assert!(app.chat_model().unwrap().pending_confirmation.is_none());
        }

        // A tool's ask box still goes back to its buttons on Esc.
        let mut answer = pending_confirmation_for_test(&mut app);
        app.chat_model_mut()
            .unwrap()
            .pending_confirmation
            .as_mut()
            .unwrap()
            .ask_mode = true;
        assert!(!press(&mut app, KeyCode::Esc));
        assert!(answer.try_recv().is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Ctrl+Q quits while any prompt is open and leaves it unanswered.
    #[test]
    fn ctrl_q_quits_from_an_open_prompt_without_answering() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = test_root("confirm-quit");
        let mut app = test_app(&root);
        for question in [false, true] {
            let mut answer = pending_confirmation_for_test(&mut app);
            if question {
                ask_human(&mut app);
            }

            let quit = handle_confirmation_key(
                app.chat_model_mut().unwrap(),
                &KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
            );

            assert!(quit, "question: {question}");
            assert!(matches!(
                answer.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            // A plain q is typed, not a quit.
            assert!(!press(&mut app, KeyCode::Char('q')));
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
