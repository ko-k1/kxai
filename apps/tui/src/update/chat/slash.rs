use crate::app::App;
use crate::model::Mode;

pub(super) fn handle_slash_command(app: &mut App, input: &str) -> bool {
    let current_dir = app.current_dir.clone();

    if input == "/new" {
        app.start_new_chat_session();
        return false;
    }

    if input == "/tab close" {
        app.close_focused_chat_tab();
        return false;
    }

    if input == "/tabs" {
        let summary = live_tab_summary(app);
        if let Some(chat) = app.chat_model_mut() {
            chat.notify_info(summary);
            chat.input.clear();
            chat.cursor = 0;
        }
        return false;
    }

    if input == "/unsplit" {
        app.collapse_chat_to_focused_pane();
        if let Some(chat) = app.chat_model_mut() {
            chat.input.clear();
            chat.cursor = 0;
        }
        return false;
    }

    if input == "/compact" {
        app.compact_chat_session();
        if let Some(chat) = app.chat_model_mut() {
            chat.input.clear();
            chat.cursor = 0;
        }
        return false;
    }

    if matches!(input, "/session" | "/sessions" | "/session list") {
        app.show_chat_session_picker(false);
        return false;
    }

    if input == "/split" {
        app.show_chat_session_picker(true);
        return false;
    }

    let chat = app.chat_model_mut().unwrap();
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

fn live_tab_summary(app: &App) -> String {
    let Some(workspace) = app.chat_workspace() else {
        return "Tabs: none".to_string();
    };
    let mut labels = Vec::new();
    for tab in workspace.tabs() {
        if tab.session_id.is_none() {
            continue;
        }
        let display_idx = labels.len() + 1;
        let title = tab
            .session_id
            .and_then(|id| app.session_store.sessions.iter().find(|info| info.id == id))
            .map(|info| {
                let title = info.title.trim();
                if title.is_empty() { "Untitled" } else { title }
            })
            .unwrap_or("Untitled");
        let focus = if tab.id == workspace.focused_tab_id() {
            "*"
        } else {
            " "
        };
        let busy = if tab.chat.agent_busy { " busy" } else { "" };
        let pending = if tab.chat.pending_confirmation.is_some() {
            " confirm"
        } else {
            ""
        };
        labels.push(format!("{focus}{display_idx}:{title}{busy}{pending}"));
    }
    if labels.is_empty() {
        return "Tabs: no saved session tabs | /new starts a blank session here".to_string();
    }
    format!(
        "Tabs: {} | Alt+Left/Right switch | Alt+1..4 jump | Ctrl+N new | Ctrl+W close",
        labels.join("  ")
    )
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{test_app, test_root};
    use super::*;
    use kxai_core::tool::ChatMessage;

    #[test]
    fn slash_new_syncs_focused_tab_and_starts_unsaved_blank_session() {
        let root = test_root("syncs-current");
        let mut app = test_app(&root);
        let existing_id = app.session_store.create_session("Ask", "old-model");
        let session_count = app.session_store.sessions.len();

        {
            let chat = app.chat_model_mut().unwrap();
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
        assert_eq!(app.chat_workspace().unwrap().tab_count(), 2);
        let tab_summary = live_tab_summary(&app);
        assert!(!tab_summary.contains("no saved session tabs"));
        assert!(!tab_summary.contains("New session"));
        assert_eq!(app.session_store.sessions.len(), session_count + 1);
        assert!(app.session_store.load_messages(existing_id).is_empty());

        let synced_id = app
            .session_store
            .sessions
            .iter()
            .map(|info| info.id)
            .find(|id| *id != existing_id)
            .unwrap();
        let synced_messages = app.session_store.load_messages(synced_id);
        assert_eq!(synced_messages.len(), 2);
        assert_eq!(synced_messages[0].message.content, "old question");
        assert_eq!(synced_messages[1].message.content, "old answer");
        let synced_info = app
            .session_store
            .sessions
            .iter()
            .find(|info| info.id == synced_id)
            .unwrap();
        assert_eq!(synced_info.message_count, 2);
        assert_eq!(synced_info.token_usage, 77);

        let chat = app.chat_model().unwrap();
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

        app.chat_model_mut()
            .unwrap()
            .send("first saved message".into());
        app.sync_chat_session();

        let new_id = app
            .session_store
            .current_id
            .expect("first message in new focused tab creates session");
        assert_ne!(new_id, existing_id);
        assert_ne!(new_id, synced_id);
        assert_eq!(app.session_store.sessions.len(), session_count + 2);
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
            app.chat_model()
                .unwrap()
                .pending_session_messages()
                .is_empty()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_new_from_split_opens_blank_full_view_and_preserves_split() {
        use ratatui::layout::Rect;

        let root = test_root("new-from-split");
        let mut app = test_app(&root);
        let first_session = app.session_store.create_session("Ask", "first-model");
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(first_session);
            tab.shell_session_id = Some(first_session);
            tab.chat.send("first pane".into());
        }
        let second_session = app.session_store.create_session("Ask", "second-model");
        let mut second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        second_chat.send("second pane".into());
        let second_tab = app
            .chat_workspace_mut()
            .unwrap()
            .add_tab(Some(second_session), second_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(second_tab, Rect::new(0, 0, 120, 30))
        );
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 2);

        assert!(!handle_slash_command(&mut app, "/new"));

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.visible_pane_count(), 1);
        assert_eq!(workspace.focused_tab().unwrap().session_id, None);
        assert_eq!(workspace.split_tab_groups()[0].len(), 2);
        assert!(
            workspace
                .tabs()
                .iter()
                .any(|tab| tab.session_id == Some(first_session))
        );
        assert!(
            workspace
                .tabs()
                .iter()
                .any(|tab| tab.session_id == Some(second_session))
        );
        assert_eq!(app.session_store.current_id, None);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_new_refuses_while_agent_busy() {
        let root = test_root("busy");
        let mut app = test_app(&root);
        let existing_id = app.session_store.create_session("Ask", "old-model");
        let session_count = app.session_store.sessions.len();

        {
            let chat = app.chat_model_mut().unwrap();
            chat.agent_busy = true;
            chat.messages.push(ChatMessage::user("in flight"));
            chat.token_usage = 55;
        }

        assert!(!handle_slash_command(&mut app, "/new"));

        assert_eq!(app.session_store.current_id, Some(existing_id));
        assert_eq!(app.chat_workspace().unwrap().tab_count(), 1);
        assert_eq!(app.session_store.sessions.len(), session_count);
        assert!(app.session_store.load_messages(existing_id).is_empty());
        assert!(app.status_message.contains("Agent is busy"));

        let chat = app.chat_model().unwrap();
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
    fn slash_split_from_new_session_page_opens_picker_without_split_mode() {
        let root = test_root("split-new-session-page");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/split"));

        let chat = app.chat_model().unwrap();
        assert!(chat.show_session_picker);
        assert!(!chat.session_picker_split);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_unsplit_dissolves_only_the_active_group() {
        use ratatui::layout::Rect;

        let root = test_root("unsplit-active-group");
        let mut app = test_app(&root);
        let first = app.chat_workspace().unwrap().focused_tab_id();
        let second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        let second = app.chat_workspace_mut().unwrap().add_tab(None, second_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(second, Rect::new(0, 0, 120, 30))
        );

        let third_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("third tab");
        let third = app
            .chat_workspace_mut()
            .unwrap()
            .add_and_focus_tab(None, third_chat);
        let fourth_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("fourth tab");
        let fourth = app.chat_workspace_mut().unwrap().add_tab(None, fourth_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(fourth, Rect::new(0, 0, 120, 30))
        );

        app.chat_model_mut().unwrap().input = "/unsplit".into();
        assert!(!handle_slash_command(&mut app, "/unsplit"));
        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.split_tab_groups(), vec![vec![first, second]]);
        assert_eq!(workspace.focused_tab_id(), fourth);
        assert_eq!(workspace.visible_pane_count(), 1);

        assert!(!handle_slash_command(&mut app, "/unsplit"));
        assert_eq!(
            app.chat_workspace().unwrap().split_tab_groups(),
            vec![vec![first, second]]
        );
        assert!(app.chat_workspace_mut().unwrap().focus_tab(third));
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_slash_command_creates_warning_notification() {
        let root = test_root("unknown-command");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.input = "/wat".into();
            chat.cursor = chat.input.len();
        }

        assert!(!handle_slash_command(&mut app, "/wat"));

        let chat = app.chat_model().unwrap();
        assert!(!chat.show_help);
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /wat. Try /help.")
        );
        assert!(chat.entries.is_empty());
        assert_eq!(chat.input, "");
        assert_eq!(chat.cursor, 0);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn removed_clear_slash_command_is_unknown_and_preserves_chat() {
        let root = test_root("removed-clear-command");
        let mut app = test_app(&root);

        {
            let chat = app.chat_model_mut().unwrap();
            chat.messages.push(ChatMessage::user("keep this message"));
            chat.token_usage = 42;
            chat.input = "/clear".into();
            chat.cursor = chat.input.len();
        }

        assert!(!handle_slash_command(&mut app, "/clear"));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "keep this message");
        assert_eq!(chat.token_usage, 42);
        assert_eq!(chat.input, "");
        assert_eq!(chat.cursor, 0);
        assert!(!chat.show_help);
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /clear. Try /help.")
        );

        let _ = std::fs::remove_dir_all(root);
    }
}
