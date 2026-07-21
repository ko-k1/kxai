use std::time::{Duration, Instant};

use crate::app::App;
use crate::model::Mode;
use crate::view::theme;

const THEME_PREVIEW_DELAY: Duration = Duration::from_millis(500);

pub(super) fn handle_slash_command(app: &mut App, input: &str) -> bool {
    if input == "/theme" || input.starts_with("/theme ") {
        handle_theme_command(app, input);
        return false;
    }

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
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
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
        "/details" => {
            chat.toggle_all_tool_details();
            chat.input.clear();
            chat.cursor = 0;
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
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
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

fn handle_theme_command(app: &mut App, input: &str) {
    let parts = input.split_whitespace().collect::<Vec<_>>();
    if parts.as_slice() == ["/theme"] {
        let mut names = theme::builtin_theme_names()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        names.extend(theme::user_theme_names());
        let items = names
            .into_iter()
            .map(|name| {
                let colors = theme::preview_theme(&name).unwrap_or_else(theme::theme);
                (name, colors)
            })
            .collect::<Vec<_>>();
        let active = theme::active_theme_name();
        let selection = items
            .iter()
            .position(|(name, _)| name == &active)
            .unwrap_or(0);
        let original = (active, theme::theme());
        if let Some(chat) = app.chat_model_mut() {
            chat.show_theme_picker = true;
            chat.theme_picker_selection = selection;
            chat.theme_picker_items = items;
            chat.theme_picker_original = Some(original);
            chat.theme_picker_preview_at = None;
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.show_session_picker = false;
            chat.pending_session_delete = None;
            chat.input.clear();
            chat.cursor = 0;
        }
        return;
    }

    let result = match parts.as_slice() {
        ["/theme", "create", name] => theme::create_user_theme(name).map(|path| {
            format!(
                "Created {}. Edit it, then run /theme {name}.",
                path.display()
            )
        }),
        ["/theme", name] => theme::set_theme(name).map(|name| format!("Theme changed to {name}.")),
        _ => Err("Usage: /theme [name] or /theme create <name>".to_string()),
    };

    if let Some(chat) = app.chat_model_mut() {
        match result {
            Ok(message) => chat.notify_info(message),
            Err(error) => chat.notify_error(error),
        }
        chat.input.clear();
        chat.cursor = 0;
    }
}

pub(super) fn handle_theme_picker_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::KeyCode;

    if !app.chat_model().is_some_and(|chat| chat.show_theme_picker) {
        return None;
    }

    let len = app
        .chat_model()
        .map(|chat| chat.theme_picker_items.len())
        .unwrap_or(0);
    match key.code {
        KeyCode::Esc => {
            let original = app.chat_model_mut().and_then(|chat| {
                chat.show_theme_picker = false;
                chat.theme_picker_items.clear();
                chat.theme_picker_preview_at = None;
                chat.theme_picker_original.take()
            });
            if let Some((name, colors)) = original {
                theme::set_theme_preview(&name, colors);
            }
        }
        KeyCode::Up | KeyCode::Char('k') if len > 0 => {
            if let Some(chat) = app.chat_model_mut() {
                chat.theme_picker_selection = (chat.theme_picker_selection + len - 1) % len;
                chat.theme_picker_preview_at = Some(Instant::now() + THEME_PREVIEW_DELAY);
            }
        }
        KeyCode::Down | KeyCode::Char('j') if len > 0 => {
            if let Some(chat) = app.chat_model_mut() {
                chat.theme_picker_selection = (chat.theme_picker_selection + 1) % len;
                chat.theme_picker_preview_at = Some(Instant::now() + THEME_PREVIEW_DELAY);
            }
        }
        KeyCode::Enter => {
            let selected = app.chat_model().and_then(|chat| {
                chat.theme_picker_items
                    .get(chat.theme_picker_selection)
                    .map(|(name, _)| name.clone())
            });
            let original = app
                .chat_model()
                .and_then(|chat| chat.theme_picker_original.clone());
            let result = selected
                .ok_or_else(|| "No theme selected".to_string())
                .and_then(|name| theme::set_theme(&name));
            if result.is_err()
                && let Some((name, colors)) = original
            {
                theme::set_theme_preview(&name, colors);
            }
            if let Some(chat) = app.chat_model_mut() {
                chat.show_theme_picker = false;
                chat.theme_picker_items.clear();
                chat.theme_picker_original = None;
                chat.theme_picker_preview_at = None;
                match result {
                    Ok(name) => chat.notify_info(format!("Theme changed to {name}.")),
                    Err(error) => chat.notify_error(error),
                }
            }
        }
        _ => {}
    }
    Some(false)
}

pub(super) fn tick_theme_picker(app: &mut App) {
    tick_theme_picker_at(app, Instant::now());
}

fn tick_theme_picker_at(app: &mut App, now: Instant) {
    let preview = {
        let Some(chat) = app.chat_model_mut() else {
            return;
        };
        if !chat.show_theme_picker {
            chat.theme_picker_preview_at = None;
            chat.theme_picker_original.take()
        } else if chat
            .theme_picker_preview_at
            .is_some_and(|preview_at| now >= preview_at)
        {
            chat.theme_picker_preview_at = None;
            chat.theme_picker_items
                .get(chat.theme_picker_selection)
                .cloned()
        } else {
            None
        }
    };
    if let Some((name, colors)) = preview {
        theme::set_theme_preview(&name, colors);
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
    fn slash_new_preserves_busy_agent_in_background_tab() {
        let root = test_root("busy");
        let mut app = test_app(&root);
        let existing_id = app.session_store.create_session("Ask", "old-model");
        let session_count = app.session_store.sessions.len();

        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(existing_id);
            tab.shell_session_id = Some(existing_id);
        }

        {
            let chat = app.chat_model_mut().unwrap();
            chat.agent_busy = true;
            chat.messages.push(ChatMessage::user("in flight"));
            chat.token_usage = 55;
        }

        assert!(!handle_slash_command(&mut app, "/new"));

        assert_eq!(app.session_store.current_id, None);
        assert_eq!(app.chat_workspace().unwrap().tab_count(), 2);
        assert_eq!(app.session_store.sessions.len(), session_count);
        assert_eq!(app.session_store.load_messages(existing_id).len(), 1);
        assert_eq!(app.status_message, "Started new session.");

        let workspace = app.chat_workspace().unwrap();
        let busy_chat = &workspace
            .tabs()
            .iter()
            .find(|tab| tab.session_id == Some(existing_id))
            .unwrap()
            .chat;
        assert!(busy_chat.agent_busy);
        assert_eq!(busy_chat.messages[0].content, "in flight");
        assert_eq!(busy_chat.token_usage, 55);
        assert!(!workspace.focused_tab().unwrap().chat.agent_busy);
        assert!(workspace.focused_tab().unwrap().chat.messages.is_empty());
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
    fn slash_theme_opens_navigable_picker_pane() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("theme-list");
        let mut app = test_app(&root);
        let original = (theme::active_theme_name(), theme::theme());
        app.chat_model_mut().unwrap().input = "/theme".into();

        assert!(!handle_slash_command(&mut app, "/theme"));

        let chat = app.chat_model().unwrap();
        assert!(chat.show_theme_picker);
        for name in [
            "terminal",
            "gruvbox",
            "aura",
            "catppuccin",
            "dracula",
            "monokai",
            "nord",
            "kanagawa",
            "ayu",
        ] {
            assert!(chat.theme_picker_items.iter().any(|(item, _)| item == name));
        }
        assert!(chat.input.is_empty());

        let initial = chat.theme_picker_selection;
        assert_eq!(
            handle_theme_picker_key(&mut app, &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            Some(false)
        );
        let (selected, preview_at) = {
            let chat = app.chat_model().unwrap();
            assert_ne!(chat.theme_picker_selection, initial);
            (
                chat.theme_picker_items[chat.theme_picker_selection]
                    .0
                    .clone(),
                chat.theme_picker_preview_at.unwrap(),
            )
        };
        tick_theme_picker_at(
            &mut app,
            preview_at.checked_sub(Duration::from_millis(1)).unwrap(),
        );
        assert_eq!(theme::active_theme_name(), original.0);
        tick_theme_picker_at(&mut app, preview_at);
        assert_eq!(theme::active_theme_name(), selected);

        assert_eq!(
            handle_theme_picker_key(&mut app, &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Some(false)
        );
        assert!(!app.chat_model().unwrap().show_theme_picker);
        assert_eq!(theme::active_theme_name(), original.0);
        assert_eq!(theme::theme(), original.1);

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
