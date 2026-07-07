use crate::app::App;
use crate::model::Mode;

use super::session_picker::session_picker_ids;

pub(super) fn handle_slash_command(app: &mut App, input: &str) -> bool {
    let current_dir = app.current_dir.clone();

    if input == "/new" {
        app.start_new_chat_session();
        return false;
    }

    if input == "/compact" {
        app.compact_chat_session();
        if let Some(chat) = app.chat_model.as_mut() {
            chat.input.clear();
            chat.cursor = 0;
        }
        return false;
    }

    if matches!(input, "/session" | "/sessions" | "/session list") {
        app.sync_chat_session();
        let current_id = app.session_store.current_id;
        if let Some(chat) = app.chat_model.as_mut() {
            chat.clear_session_search();
        }
        let selection = session_picker_ids(app)
            .iter()
            .position(|id| Some(*id) == current_id)
            .unwrap_or(0);
        if let Some(chat) = app.chat_model.as_mut() {
            chat.show_session_picker = true;
            chat.session_picker_selection = selection;
            chat.pending_session_delete = None;
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.input.clear();
            chat.cursor = 0;
        }
        return false;
    }

    let chat = app.chat_model.as_mut().unwrap();
    match input {
        "/help" => {
            chat.show_help = true;
            chat.show_session_picker = false;
            chat.show_agent_picker = false;
            chat.pending_session_delete = None;
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/exit" | "/quit" => {
            app.mode = Mode::TaskList;
            false
        }
        "/retry" => {
            chat.retry_last_input();
            false
        }
        "/cost" => {
            let usage = chat.token_usage;
            let limit = chat.max_tokens;
            let pct = if limit > 0 {
                usage as f64 / limit as f64 * 100.0
            } else {
                0.0
            };
            chat.notify_info(format!("Token usage: {usage} / {limit} ({pct:.1}%)"));
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/model" => {
            chat.notify_info(format!("Project: {current_dir}"));
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/agent" => {
            chat.show_agent_picker = true;
            chat.show_session_picker = false;
            chat.show_help = false;
            chat.pending_session_delete = None;
            chat.agent_picker_selection = 0;
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/init" => {
            let koteli_dir = std::path::Path::new(&current_dir).join(".koteli");
            let result = (|| -> std::io::Result<()> {
                std::fs::create_dir_all(&koteli_dir)?;
                let toml_path = koteli_dir.join("koteli.toml");
                if !toml_path.exists() {
                    std::fs::write(
                        &toml_path,
                        r#"# Project init config — overrides .kxai/ defaults
allow_destructive = true
"#,
                    )?;
                }
                let ignore_path = koteli_dir.join(".agentignore");
                if !ignore_path.exists() {
                    std::fs::write(
                        &ignore_path,
                        r#"# Agent ignore patterns (glob syntax, one per line)
# .git/
# target/
# node_modules/
"#,
                    )?;
                }
                Ok(())
            })();
            match result {
                Ok(_) => chat.notify_info(format!(
                    "Created .koteli/ project config at {}",
                    koteli_dir.display()
                )),
                Err(e) => chat.notify_error(format!("Failed to create koteli config: {e}")),
            }
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        _ => {
            chat.notify_warn(format!("Unknown command: {input}. Try /help."));
            chat.input.clear();
            chat.cursor = 0;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{test_app, test_root};
    use super::*;
    use kxai_core::tool::ChatMessage;

    #[test]
    fn slash_new_syncs_current_session_and_starts_unsaved_blank_chat() {
        let root = test_root("syncs-current");
        let mut app = test_app(&root);
        let old_id = app.session_store.create_session("Ask", "old-model");
        let session_count = app.session_store.sessions.len();

        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.messages.push(ChatMessage::user("old question"));
            chat.messages.push(ChatMessage::assistant("old answer"));
            chat.token_usage = 77;
            chat.input = "draft input".into();
            chat.cursor = chat.input.len();
            chat.show_help = true;
            chat.show_agent_picker = true;
            chat.show_session_picker = true;
        }

        assert!(!handle_slash_command(&mut app, "/new"));

        assert_eq!(app.session_store.current_id, None);
        assert_eq!(app.session_store.sessions.len(), session_count);

        let old_messages = app.session_store.load_messages(old_id);
        assert_eq!(old_messages.len(), 2);
        assert_eq!(old_messages[0].message.content, "old question");
        assert_eq!(old_messages[1].message.content, "old answer");
        let old_info = app
            .session_store
            .sessions
            .iter()
            .find(|info| info.id == old_id)
            .unwrap();
        assert_eq!(old_info.message_count, 2);
        assert_eq!(old_info.token_usage, 77);

        let chat = app.chat_model.as_ref().unwrap();
        assert!(chat.messages.is_empty());
        assert_eq!(chat.token_usage, 0);
        assert_eq!(chat.input, "");
        assert_eq!(chat.cursor, 0);
        assert!(!chat.show_help);
        assert!(!chat.show_agent_picker);
        assert!(!chat.show_session_picker);
        assert!(chat.pending_session_messages().is_empty());
        assert!(!chat.session_token_needs_sync());
        assert!(chat.entries.is_empty());
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("Started new session"))
        );

        app.chat_model
            .as_mut()
            .unwrap()
            .send("first saved message".into());
        app.sync_chat_session();

        let new_id = app
            .session_store
            .current_id
            .expect("first message creates session");
        assert_ne!(new_id, old_id);
        assert_eq!(app.session_store.sessions.len(), session_count + 1);
        let new_info = app.session_store.current_info().unwrap();
        assert_eq!(new_info.id, new_id);
        assert_eq!(new_info.agent, "Refactor");
        assert_eq!(new_info.model, "unit-model");
        assert_eq!(new_info.message_count, 1);
        assert_eq!(new_info.token_usage, 0);
        let new_messages = app.session_store.load_messages(new_id);
        assert_eq!(new_messages.len(), 1);
        assert_eq!(new_messages[0].message.content, "first saved message");
        assert!(
            app.chat_model
                .as_ref()
                .unwrap()
                .pending_session_messages()
                .is_empty()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_new_refuses_while_agent_busy() {
        let root = test_root("busy");
        let mut app = test_app(&root);
        let old_id = app.session_store.create_session("Ask", "old-model");
        let session_count = app.session_store.sessions.len();

        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.agent_busy = true;
            chat.messages.push(ChatMessage::user("in flight"));
            chat.token_usage = 55;
        }

        assert!(!handle_slash_command(&mut app, "/new"));

        assert_eq!(app.session_store.current_id, Some(old_id));
        assert_eq!(app.session_store.sessions.len(), session_count);
        assert!(app.session_store.load_messages(old_id).is_empty());
        assert!(app.status_message.contains("Agent is busy"));

        let chat = app.chat_model.as_ref().unwrap();
        assert!(chat.agent_busy);
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "in flight");
        assert_eq!(chat.token_usage, 55);
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("starting a new session"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_slash_command_creates_warning_notification() {
        let root = test_root("unknown-command");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/wat"));

        let chat = app.chat_model.as_ref().unwrap();
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /wat. Try /help.")
        );
        assert!(
            chat.entries
                .iter()
                .all(|entry| entry.text != "Unknown command: /wat. Try /help.")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn removed_clear_slash_command_is_unknown_and_preserves_chat() {
        let root = test_root("removed-clear-command");
        let mut app = test_app(&root);

        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.messages.push(ChatMessage::user("keep this message"));
            chat.token_usage = 42;
            chat.input = "/clear".into();
            chat.cursor = chat.input.len();
        }

        assert!(!handle_slash_command(&mut app, "/clear"));

        let chat = app.chat_model.as_ref().unwrap();
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "keep this message");
        assert_eq!(chat.token_usage, 42);
        assert_eq!(chat.input, "");
        assert_eq!(chat.cursor, 0);
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /clear. Try /help.")
        );

        let _ = std::fs::remove_dir_all(root);
    }
}
