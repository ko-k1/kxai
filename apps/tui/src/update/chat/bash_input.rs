//! Routing keys into a running interactive `bash` call's terminal.
//!
//! When a `bash` call is waiting for a line (`ChatModel.interactive_call_id`
//! is set), the composer becomes a line input for that call instead of the
//! chat draft. Printable text edits the buffer, Enter sends the line to the
//! command's terminal, Esc clears the draft, and Ctrl+X detaches and leaves
//! the command running. The buffer is masked when the last prompt line looks
//! secret (a password or passphrase prompt).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;

/// Route `key` into the active interactive bash input, if any. Returns true
/// when the key was consumed, so the normal chat composer does not see it.
pub(super) fn on_key(app: &mut App, key: &KeyEvent) -> bool {
    // Non-Enter keys only mutate the ephemeral buffer; they never need the
    // daemon, so the mutable chat borrow is dropped before the match ends.
    if key.code != KeyCode::Enter {
        let Some(chat) = app.chat_model_mut() else {
            return false;
        };
        if chat.interactive_call_id.is_none() {
            return false;
        }
        match key.code {
            KeyCode::Char(ch) if key.modifiers == KeyModifiers::NONE => {
                chat.interactive_buffer.push(ch);
                true
            }
            KeyCode::Esc => {
                chat.interactive_buffer.clear();
                true
            }
            KeyCode::Char('x') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                // Detach: stop answering this call, leave it running.
                chat.interactive_call_id = None;
                chat.interactive_buffer.clear();
                chat.interactive_masked = false;
                true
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
            let call_id = chat.interactive_call_id.clone();
            let conversation_id = chat.conversation_id().map(|id| id.to_owned());
            let line = std::mem::take(&mut chat.interactive_buffer);
            chat.interactive_call_id = None;
            chat.interactive_masked = false;
            (call_id, conversation_id, line)
        };
        let (Some(call_id), Some(conversation_id), line) = send else {
            return false;
        };
        if !line.trim().is_empty() {
            app.send_agent_input(&conversation_id, &call_id, &line);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::on_key;
    use crate::update::chat::test_support::{test_app, test_root};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use uuid::Uuid;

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
        assert!(chat.interactive_call_id.is_none());
        drop(root);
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
}
