//! Routing keys into a running interactive `bash` call's terminal.
//!
//! When a `bash` call is waiting for a line (`ChatModel.interactive_call_id`
//! is set), the composer becomes a line input for that call instead of the
//! chat draft. Printable text edits the buffer, Enter sends the line (even an
//! empty one) to the command's terminal and keeps the input focused for the
//! command's next prompt, Esc clears the line (with none typed it is the
//! chat's Esc, which stops the turn), and Ctrl+X detaches and leaves the
//! command running. Focus ends when the call finishes. The buffer
//! is masked when the last prompt line looks secret (a password or passphrase
//! prompt).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;
use crate::model::chat::{ChatModel, ToolActionState};

/// Route `key` into the active interactive bash input, if any. Returns true
/// when the key was consumed, so the normal chat composer does not see it.
pub(super) fn on_key(app: &mut App, key: &KeyEvent) -> bool {
    // A pending tool confirmation is modal: its keys (hjkl, Tab, Enter, Esc)
    // must reach the dialog, not the bash buffer. The call shows as running
    // while it waits for approval, so its input may already be focused.
    if app
        .chat_model()
        .is_some_and(|chat| chat.pending_confirmation.is_some())
    {
        return false;
    }
    // Non-Enter keys only mutate the ephemeral buffer; they never need the
    // daemon, so the mutable chat borrow is dropped before the match ends.
    if key.code != KeyCode::Enter {
        let Some(chat) = app.chat_model_mut() else {
            return false;
        };
        // Ctrl+X can focus a call even when none is active; every other key
        // needs an active input.
        if (key.code != KeyCode::Char('x') || !key.modifiers.contains(KeyModifiers::CONTROL))
            && chat.interactive_call_id.is_none()
        {
            return false;
        }
        match key.code {
            // Shift is part of the character (capitals, `?`, `@`): without
            // it they would fall through into the hidden chat draft.
            KeyCode::Char(ch) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                chat.interactive_buffer.push(ch);
                true
            }
            // WHY only with a line typed: every running command has this
            // input, and one that took each Esc left no way to stop the turn
            // but Ctrl+X first (T-497).
            KeyCode::Esc if !chat.interactive_buffer.is_empty() => {
                chat.interactive_buffer.clear();
                true
            }
            KeyCode::Char('x') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if chat.interactive_call_id.is_some() {
                    // Detach: stop answering this call, leave it running.
                    chat.interactive_call_id = None;
                    chat.interactive_buffer.clear();
                    chat.interactive_masked = false;
                    true
                } else {
                    // Focus the newest running interactive `bash` call so the
                    // user can answer it without a prior Ctrl+X.
                    find_running_interactive_call(chat).is_some_and(|call_id| {
                        chat.interactive_call_id = Some(call_id);
                        true
                    })
                }
            }
            KeyCode::Backspace => {
                chat.interactive_buffer.pop();
                true
            }
            _ => false,
        }
    } else {
        // Enter: extract the call target and the buffered line under the
        // borrow, then send via the daemon once the borrow is dropped.
        let send = {
            let Some(chat) = app.chat_model_mut() else {
                return false;
            };
            // WHY focus stays: one command often prompts several times
            // (sudo password, then `Proceed? [Y/n]`). The call keeps the
            // composer until it finishes or the user detaches with Ctrl+X;
            // dropping focus here sent the next answer into the chat draft.
            // The mask also stays: the next output line re-evaluates it.
            let call_id = chat.interactive_call_id.clone();
            let conversation_id = chat.conversation_id().map(|id| id.to_owned());
            let line = std::mem::take(&mut chat.interactive_buffer);
            (call_id, conversation_id, line)
        };
        let (Some(call_id), Some(conversation_id), line) = send else {
            return false;
        };
        // An empty line is a real answer: Enter accepts a `[Y/n]` default.
        app.send_agent_input(&conversation_id, &call_id, &line);
        true
    }
}

/// Find the id of the newest running interactive `bash` call, if any.
///
/// Walks the entries newest-first so a call that just started is focused
/// before an older one that is still running.
fn find_running_interactive_call(chat: &ChatModel) -> Option<String> {
    chat.entries
        .iter()
        .rev()
        .find_map(|entry| match &entry.action {
            Some(ToolActionState::Running {
                id,
                interactive: true,
                ..
            }) => Some(id.clone()),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::on_key;
    use crate::model::chat::{ChatEntry, ChatEntryKind, ToolActionState};
    use crate::update::chat::test_support::{test_app, test_root};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use uuid::Uuid;

    fn focused_app(name: &str) -> (crate::app::App, std::path::PathBuf) {
        let root = test_root(name);
        let mut app = test_app(&root);
        let chat = app.chat_model_mut().unwrap();
        chat.bind_conversation(Some(Uuid::nil()));
        chat.interactive_call_id = Some("call-1".into());
        (app, root)
    }

    /// Regression: `handle_key` returns "quit"; a key the bash input
    /// consumed used to return `true` from it and exit the TUI.
    #[test]
    fn consumed_keys_do_not_quit_the_tui() {
        let (mut app, _root) = focused_app("bash-input-no-quit");
        for key in [
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
            // Ctrl+X detaches; refocused below so Enter also hits the input.
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        ] {
            assert!(
                !crate::event::handle_key(key, &mut app),
                "{key:?} quit the TUI"
            );
        }
        assert!(app.chat_model().unwrap().interactive_call_id.is_none());

        let chat = app.chat_model_mut().unwrap();
        chat.interactive_call_id = Some("call-1".into());
        chat.interactive_buffer = "yes".into();
        assert!(!crate::event::handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut app,
        ));
        let chat = app.chat_model().unwrap();
        assert!(chat.interactive_buffer.is_empty());
        assert!(
            chat.input.is_empty(),
            "typed keys leaked into the chat draft"
        );
    }

    /// T-497, live: while a command ran the screen said "esc to interrupt",
    /// but its input line took every Esc. With nothing typed there, Esc
    /// twice stops the turn, and leaves the chat draft the line hides alone.
    #[test]
    fn esc_clears_what_is_typed_then_stops_the_turn() {
        for draft in ["", "/undo", "look at @src", "later"] {
            let (mut app, _root) = focused_app("bash-input-esc");
            let chat = app.chat_model_mut().unwrap();
            chat.agent_busy = true;
            chat.input = draft.into();
            chat.cursor = draft.len();
            chat.interactive_buffer = "ye".into();
            let mut esc = || {
                let key = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
                assert!(!crate::event::handle_key(key, &mut app));
                let chat = app.chat_model().unwrap();
                assert_eq!(chat.input, draft);
                (
                    chat.interactive_buffer.clone(),
                    chat.is_interrupt_armed(),
                    chat.agent_busy,
                )
            };

            assert_eq!(esc(), (String::new(), false, true), "{draft}: cleared");
            assert_eq!(esc(), (String::new(), true, true), "{draft}: armed");
            assert_eq!(esc(), (String::new(), false, false), "{draft}: stopped");
            // Seen live: the composer still took lines for the ended command.
            let chat = app.chat_model().unwrap();
            assert_eq!(chat.interactive_call_id, None, "{draft}");
        }
    }

    /// What is open above the chat still closes before Esc arms the stop.
    #[test]
    fn esc_closes_the_help_pane_before_it_arms_the_stop() {
        let (mut app, _root) = focused_app("bash-input-esc-help");
        let chat = app.chat_model_mut().unwrap();
        chat.agent_busy = true;
        chat.show_help = true;

        let key = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!crate::event::handle_key(key, &mut app));

        let chat = app.chat_model().unwrap();
        assert!(!chat.show_help);
        assert!(!chat.is_interrupt_armed());
    }

    #[test]
    fn shifted_characters_go_to_the_bash_buffer() {
        let (mut app, _root) = focused_app("bash-input-shift");
        for ch in ['P', 'a', '?', '@'] {
            let modifiers = if ch == 'a' {
                KeyModifiers::NONE
            } else {
                KeyModifiers::SHIFT
            };
            assert!(on_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char(ch), modifiers)
            ));
        }
        let chat = app.chat_model().unwrap();
        assert_eq!(chat.interactive_buffer, "Pa?@");
        assert!(chat.input.is_empty(), "leaked into the chat draft");
    }

    #[test]
    fn paste_goes_to_the_bash_buffer_not_the_chat_draft() {
        let (mut app, _root) = focused_app("bash-input-paste");
        crate::event::handle_paste("s3cr3t!\n", &mut app);
        let chat = app.chat_model().unwrap();
        assert_eq!(chat.interactive_buffer, "s3cr3t!");
        assert!(chat.input.is_empty(), "leaked into the chat draft");
    }

    #[test]
    fn pending_confirmation_keeps_its_keys() {
        let (mut app, _root) = focused_app("bash-input-confirmation");
        let mut response =
            crate::update::chat::test_support::pending_confirmation_for_test(&mut app);
        for code in [KeyCode::Char('l'), KeyCode::Tab, KeyCode::Char('h')] {
            assert!(!on_key(&mut app, &KeyEvent::new(code, KeyModifiers::NONE)));
        }
        assert!(app.chat_model().unwrap().interactive_buffer.is_empty());

        // Esc denies the tool instead of clearing the bash buffer.
        assert!(!crate::event::handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &mut app,
        ));
        assert!(matches!(
            response.try_recv(),
            Ok(koteli_core::chat::ConfirmationAction::Deny)
        ));
        let chat = app.chat_model().unwrap();
        assert!(chat.pending_confirmation.is_none());
        // Once the dialog closes, the call's input is still focused.
        assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));
    }

    #[test]
    fn enter_sends_the_buffer_to_the_waiting_call() {
        let root = test_root("bash-input-enter");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.bind_conversation(Some(Uuid::nil()));
            chat.interactive_call_id = Some("call-1".into());
            chat.interactive_buffer = "yes".to_owned();
        }
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(on_key(&mut app, &key));
        let chat = app.chat_model().unwrap();
        assert!(chat.interactive_buffer.is_empty());
        // The call keeps the composer for its next prompt.
        assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));
        drop(root);
    }

    /// Regression: `sudo` then `Proceed? [Y/n]` — the second answer went to
    /// the chat draft because Enter dropped focus, and a bare Enter (accept
    /// the default) was never sent.
    #[test]
    fn a_second_prompt_and_a_bare_enter_are_answered_in_place() {
        let (mut app, _root) = focused_app("bash-input-second-prompt");
        app.chat_model_mut().unwrap().interactive_masked = true;
        // The test app has no daemon: an attempted send leaves a "could not
        // be delivered" notice. Clear before each Enter so the notice proves
        // that Enter sent (identical consecutive notices collapse).
        let enter_sends = |app: &mut crate::app::App| {
            app.chat_model_mut().unwrap().notifications.clear();
            let quit =
                crate::event::handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), app);
            assert!(!quit, "Enter quit the TUI");
            app.chat_model()
                .unwrap()
                .notifications
                .iter()
                .any(|notice| notice.text.contains("bash input could not be delivered"))
        };
        let type_text = |app: &mut crate::app::App, text: &str| {
            for ch in text.chars() {
                crate::event::handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), app);
            }
        };

        type_text(&mut app, "pw");
        assert!(enter_sends(&mut app), "password not sent");
        // The mask holds until new output re-evaluates the prompt.
        assert!(app.chat_model().unwrap().interactive_masked);

        type_text(&mut app, "y");
        assert!(enter_sends(&mut app), "second answer not sent");

        // A bare Enter accepts a default and is still sent.
        assert!(enter_sends(&mut app), "bare Enter not sent");

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));
        assert!(
            chat.input.is_empty(),
            "an answer leaked into the chat draft"
        );
    }

    #[test]
    fn escape_clears_the_draft_and_ctrl_x_detaches() {
        let root = test_root("bash-input-escape");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.bind_conversation(Some(Uuid::nil()));
            chat.interactive_call_id = Some("call-1".into());
            chat.interactive_buffer = "no".to_owned();
        }

        assert!(on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        let chat = app.chat_model().unwrap();
        assert!(chat.interactive_buffer.is_empty());
        assert!(chat.interactive_call_id.is_some()); // Esc only clears the draft

        {
            let chat = app.chat_model_mut().unwrap();
            chat.interactive_buffer = "maybe".to_owned();
        }
        assert!(on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        ));
        let chat = app.chat_model().unwrap();
        assert!(chat.interactive_buffer.is_empty());
        assert!(chat.interactive_call_id.is_none()); // Ctrl+X detaches
        drop(root);
    }

    #[test]
    fn ctrl_x_focuses_a_running_interactive_call_when_not_active() {
        let root = test_root("bash-input-focus");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.bind_conversation(Some(Uuid::nil()));
            chat.interactive_call_id = None; // not actively answering
            // A running interactive `bash` call awaits the user's answer.
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::ToolCall,
                text: "[bash] {\"command\":\"sudo -v\"}".into(),
                action: Some(ToolActionState::running_interactive("call-1".into())),
            });
        }
        assert!(on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        ));
        let chat = app.chat_model().unwrap();
        assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));
        drop(root);
    }

    #[test]
    fn ctrl_x_toggles_detach_then_focus() {
        let root = test_root("bash-input-toggle");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.bind_conversation(Some(Uuid::nil()));
            chat.interactive_call_id = Some("call-1".into());
            chat.interactive_buffer = "yes".to_owned();
        }
        // Ctrl+X detaches.
        assert!(on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        ));
        let chat = app.chat_model().unwrap();
        assert!(chat.interactive_call_id.is_none());
        assert!(chat.interactive_buffer.is_empty());
        let _ = chat;

        // Re-focus with Ctrl+X.
        {
            let chat = app.chat_model_mut().unwrap();
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::ToolCall,
                text: "[bash] {\"command\":\"sudo -v\"}".into(),
                action: Some(ToolActionState::running_interactive("call-2".into())),
            });
        }
        assert!(on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        ));
        let chat = app.chat_model().unwrap();
        assert_eq!(chat.interactive_call_id.as_deref(), Some("call-2"));
        drop(root);
    }
}
