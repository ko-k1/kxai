use std::time::{Duration, Instant};

use kxai_core::chat::ConfirmationAction;
use uuid::Uuid;

use crate::app::App;
use crate::model::Mode;
use crate::model::chat::{AgentType, SLASH_COMMANDS};

fn handle_slash_command(app: &mut App, input: &str) -> bool {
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
        let selection = session_picker_ids(app)
            .iter()
            .position(|id| Some(*id) == current_id)
            .unwrap_or(0);
        if let Some(chat) = app.chat_model.as_mut() {
            chat.show_session_picker = true;
            chat.session_picker_selection = selection;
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

fn session_picker_ids(app: &App) -> Vec<Uuid> {
    let mut sessions: Vec<_> = app.session_store.sessions.iter().collect();
    sessions.sort_by_key(|info| info.updated_at);
    sessions.reverse();
    sessions.into_iter().map(|info| info.id).collect()
}

fn normal_chat_tab_agent(chat: &crate::model::chat::ChatModel) -> Option<AgentType> {
    if chat.input.starts_with('/')
        || chat.agent_busy
        || chat.show_help
        || chat.show_agent_picker
        || chat.show_session_picker
    {
        return None;
    }

    Some(chat.current_agent.next_in_rotation())
}

fn should_open_shell_from_key(app: &App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    let KeyCode::Char('$') = key.code else {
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

    app.chat_model.as_ref().is_some_and(|chat| {
        chat.input.is_empty()
            && chat.cursor == 0
            && !chat.agent_busy
            && chat.pending_confirmation.is_none()
            && !chat.show_help
            && !chat.show_agent_picker
            && !chat.show_session_picker
    })
}

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;

    // Handle agent picker Enter before borrowing chat
    if key.code == KeyCode::Enter {
        let session_selection = app.chat_model.as_ref().and_then(|chat| {
            if chat.show_session_picker {
                Some(chat.session_picker_selection)
            } else {
                None
            }
        });
        if let Some(selection) = session_selection {
            let session_ids = session_picker_ids(app);
            if let Some(session_id) = session_ids.get(selection) {
                app.switch_chat_session(*session_id);
            } else if let Some(chat) = app.chat_model.as_mut() {
                chat.show_session_picker = false;
            }
            return false;
        }

        let selection = app.chat_model.as_ref().and_then(|c| {
            if c.show_agent_picker {
                Some(c.agent_picker_selection)
            } else {
                None
            }
        });
        if let Some(idx) = selection {
            let agents = AgentType::list();
            if let Some(&agent) = agents.get(idx) {
                app.switch_active_agent(agent);
            }
            if let Some(chat) = app.chat_model.as_mut() {
                chat.show_agent_picker = false;
            }
            return false;
        }
    }

    if app.shell_input_active() {
        return app.handle_shell_key(key);
    }

    if should_open_shell_from_key(app, key) {
        app.open_shell_pane();
        return false;
    }

    let session_count = app.session_store.sessions.len();
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => {
            app.mode = Mode::TaskList;
            return false;
        }
    };

    // Confirmation dialog takes priority over all other key handling
    if chat.pending_confirmation.is_some() {
        return handle_confirmation_key(chat, key);
    }

    if chat.show_session_picker {
        match key.code {
            KeyCode::Esc => {
                chat.show_session_picker = false;
                return false;
            }
            KeyCode::Up => {
                if session_count > 0 {
                    chat.session_picker_selection = if chat.session_picker_selection == 0 {
                        session_count - 1
                    } else {
                        chat.session_picker_selection - 1
                    };
                }
                return false;
            }
            KeyCode::Down => {
                if session_count > 0 {
                    chat.session_picker_selection =
                        (chat.session_picker_selection + 1) % session_count;
                }
                return false;
            }
            KeyCode::PageUp => {
                chat.session_picker_selection = chat.session_picker_selection.saturating_sub(5);
                return false;
            }
            KeyCode::PageDown => {
                if session_count > 0 {
                    chat.session_picker_selection =
                        (chat.session_picker_selection + 5).min(session_count - 1);
                }
                return false;
            }
            _ => {}
        }
    }

    let is_slash = chat.input.starts_with('/');

    // Detect paste: if Enter arrives within 50ms of the previous key event,
    // it's part of a paste — insert newline instead of sending.
    let now = Instant::now();
    let rapid_arrival = match chat.last_key_time {
        Some(t) => now.saturating_duration_since(t) < Duration::from_millis(50),
        None => false,
    };
    chat.last_key_time = Some(now);

    let agents = AgentType::list();

    match key.code {
        KeyCode::Esc if chat.show_agent_picker => {
            chat.show_agent_picker = false;
            false
        }
        KeyCode::Up if chat.show_agent_picker => {
            let len = agents.len();
            chat.agent_picker_selection = (chat.agent_picker_selection + len - 1) % len;
            false
        }
        KeyCode::Down if chat.show_agent_picker => {
            let len = agents.len();
            chat.agent_picker_selection = (chat.agent_picker_selection + 1) % len;
            false
        }
        KeyCode::F(1) => {
            chat.show_help = !chat.show_help;
            chat.show_session_picker = false;
            chat.show_agent_picker = false;
            false
        }
        KeyCode::Esc if chat.show_help => {
            chat.show_help = false;
            false
        }
        KeyCode::Esc if is_slash && chat.input.len() > 1 => {
            chat.input.truncate(1);
            chat.cursor = chat.cursor.min(1);
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc if is_slash => {
            chat.input.clear();
            chat.cursor = 0;
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc if chat.agent_busy && chat.is_interrupt_armed() => {
            chat.interrupt();
            false
        }
        KeyCode::Esc if chat.agent_busy => {
            chat.arm_interrupt();
            false
        }
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            use crossterm::event::KeyModifiers;
            if key
                .modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL)
            {
                chat.insert_at_cursor('\n');
                false
            } else if rapid_arrival {
                chat.insert_at_cursor('\n');
                if is_slash {
                    chat.reset_slash_selection();
                }
                false
            } else {
                // Extract input and clear chat, then drop borrow
                let (input_text, is_slash_cmd) = {
                    let input = chat.input.trim().to_string();
                    if input.is_empty() || (chat.agent_busy && !is_slash) {
                        return false;
                    }
                    let is_slash = input.starts_with('/');
                    chat.input.clear();
                    chat.cursor = 0;
                    if is_slash {
                        chat.reset_slash_selection();
                    }
                    (input, is_slash)
                };
                // chat borrow is dropped — can re-borrow app
                if is_slash_cmd {
                    handle_slash_command(app, &input_text)
                } else if let Some(c) = app.chat_model.as_mut() {
                    c.send(input_text);
                    false
                } else {
                    false
                }
            }
        }
        KeyCode::Backspace => {
            chat.delete_before_cursor();
            if is_slash {
                chat.reset_slash_selection();
            }
            false
        }
        KeyCode::Left => {
            chat.cursor_left();
            false
        }
        KeyCode::Right => {
            chat.cursor_right();
            false
        }
        KeyCode::Up if is_slash => {
            chat.slash_selection_up(chat.slash_cmd_count());
            false
        }
        KeyCode::Up => {
            if chat.input.is_empty() {
                chat.scroll_up();
            } else {
                let prev = chat.cursor;
                chat.cursor_up();
                if chat.cursor == prev {
                    if chat.cursor == 0 {
                        chat.history_up();
                    } else {
                        chat.cursor = 0;
                    }
                }
            }
            false
        }
        KeyCode::Down if is_slash => {
            chat.slash_selection_down(chat.slash_cmd_count());
            false
        }
        KeyCode::Down => {
            if chat.input.is_empty() {
                chat.scroll_down();
            } else {
                let prev = chat.cursor;
                chat.cursor_down();
                if chat.cursor == prev {
                    if chat.cursor == chat.input.len() {
                        chat.history_down();
                    } else {
                        chat.cursor = chat.input.len();
                    }
                }
            }
            false
        }
        KeyCode::PageUp => {
            chat.scroll_up();
            false
        }
        KeyCode::PageDown => {
            chat.scroll_down();
            false
        }
        KeyCode::Tab if is_slash => {
            let trimmed = chat.input.trim().to_string();
            let matching: Vec<&&str> = SLASH_COMMANDS
                .iter()
                .filter(|c| c.starts_with(&trimmed))
                .collect();
            let display: Vec<&&str> = if matching.is_empty() && trimmed.len() > 1 {
                SLASH_COMMANDS.iter().collect()
            } else {
                matching
            };
            let count = display.len();
            if count > 0 {
                let sel = chat.slash_selection.min(count.saturating_sub(1));
                chat.complete_to_selected(display[sel]);
            }
            false
        }
        KeyCode::Tab => {
            if let Some(next_agent) = normal_chat_tab_agent(chat) {
                app.switch_active_agent(next_agent);
            }
            false
        }
        KeyCode::Char(c) => {
            chat.insert_at_cursor(c);
            if is_slash {
                chat.reset_slash_selection();
            }
            false
        }
        _ => false,
    }
}

fn handle_confirmation_key(
    chat: &mut crate::model::chat::ChatModel,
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
            KeyCode::Tab | KeyCode::Right => {
                let pc = chat.pending_confirmation.as_mut().unwrap();
                pc.selection = (pc.selection + 1) % 5;
                false
            }
            KeyCode::BackTab | KeyCode::Left => {
                let pc = chat.pending_confirmation.as_mut().unwrap();
                pc.selection = (pc.selection + 4) % 5;
                false
            }
            _ => false,
        }
    }
}

pub fn on_mouse(app: &mut App, ev: &crossterm::event::MouseEvent) {
    use crossterm::event::MouseEventKind;
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return,
    };
    let pos = ratatui::layout::Position::new(ev.column, ev.row);
    if matches!(ev.kind, MouseEventKind::Down(_)) && chat.show_help && chat.help_area.contains(pos)
    {
        chat.show_help = false;
        return;
    }
    if matches!(ev.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_))
        && chat.scrollbar_area.contains(pos)
        && chat.max_scroll > 0
    {
        let row = ev.row.saturating_sub(chat.scrollbar_area.y) as usize;
        let track_h = chat.scrollbar_area.height as usize;
        let new_scroll = row * chat.max_scroll / track_h;
        chat.scroll = new_scroll.min(chat.max_scroll);
        chat.auto_scroll = chat.scroll >= chat.max_scroll;
        return;
    }
    match ev.kind {
        MouseEventKind::ScrollUp => {
            chat.scroll_up();
        }
        MouseEventKind::ScrollDown => {
            chat.scroll_down();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use async_trait::async_trait;
    use kxai_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use kxai_core::tool::{ChatMessage, ToolDef};

    use crate::model::chat::ChatModel;
    use crate::session::SessionStore;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, String> {
            Ok(ChatResponse {
                content: String::new(),
                tool_calls: Vec::new(),
                token_usage: 0,
            })
        }
    }

    fn test_root(name: &str) -> PathBuf {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "kxai-new-session-{name}-{}-{suffix}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    fn test_app(root: &Path) -> App {
        let mut app = App::new_disconnected();
        app.session_store = SessionStore::new(root);

        let backend = Arc::new(NoopBackend);
        let config = ChatConfig {
            max_tokens: 1234,
            system_prompt: "test".into(),
            ..Default::default()
        };
        let mut chat = ChatModel::new(backend, Vec::new(), config);
        chat.current_agent = AgentType::Refactor;
        chat.model_name = "unit-model".into();
        app.chat_model = Some(chat);
        app.mode = Mode::Chat;
        app
    }

    #[test]
    fn normal_chat_tab_agent_rotates_only_in_normal_chat_state() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.current_agent = AgentType::Ask;
        chat.input = "draft".into();
        chat.cursor = chat.input.len();

        assert_eq!(normal_chat_tab_agent(&chat), Some(AgentType::Refactor));

        chat.input = "/ag".into();
        assert_eq!(normal_chat_tab_agent(&chat), None);
        chat.input.clear();

        chat.show_help = true;
        assert_eq!(normal_chat_tab_agent(&chat), None);
        chat.show_help = false;

        chat.show_agent_picker = true;
        assert_eq!(normal_chat_tab_agent(&chat), None);
        chat.show_agent_picker = false;

        chat.show_session_picker = true;
        assert_eq!(normal_chat_tab_agent(&chat), None);
        chat.show_session_picker = false;

        chat.agent_busy = true;
        assert_eq!(normal_chat_tab_agent(&chat), None);
    }

    #[test]
    fn tab_completes_slash_command_without_rotating_agent() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.current_agent = AgentType::Ask;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model.as_ref().unwrap();
        assert_eq!(chat.input, "/agent");
        assert_eq!(chat.cursor, "/agent".len());
        assert_eq!(chat.current_agent, AgentType::Ask);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_slash_command_while_agent_busy() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab-busy");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.agent_busy = true;
            chat.current_agent = AgentType::Ask;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model.as_ref().unwrap();
        assert!(chat.agent_busy);
        assert_eq!(chat.input, "/agent");
        assert_eq!(chat.cursor, "/agent".len());
        assert_eq!(chat.current_agent, AgentType::Ask);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dollar_is_the_only_empty_input_shell_trigger() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-trigger");
        let app = test_app(&root);

        assert!(should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('$'), KeyModifiers::SHIFT)
        ));
        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('>'), KeyModifiers::SHIFT)
        ));
        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('$'), KeyModifiers::CONTROL)
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dollar_shell_trigger_requires_normal_empty_chat_input() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-trigger-non-empty");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.input = "echo ".into();
            chat.cursor = chat.input.len();
        }

        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('$'), KeyModifiers::SHIFT)
        ));

        {
            let chat = app.chat_model.as_mut().unwrap();
            chat.input.clear();
            chat.cursor = 0;
            chat.show_help = true;
        }
        assert!(!should_open_shell_from_key(
            &app,
            &KeyEvent::new(KeyCode::Char('$'), KeyModifiers::SHIFT)
        ));

        let _ = std::fs::remove_dir_all(root);
    }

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
