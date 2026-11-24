use uuid::Uuid;

use crate::app::App;
use crate::model::chat::SessionRenameState;

fn session_picker_count(app: &App) -> usize {
    let sessions = app.picker_sessions();
    app.chat_model()
        .map(|chat| chat.session_picker_ids(&sessions).len())
        .unwrap_or(0)
}

fn selected_session_picker_id(app: &App) -> Option<Uuid> {
    let sessions = app.picker_sessions();
    app.chat_model().and_then(|chat| {
        chat.session_picker_ids(&sessions)
            .get(chat.session_picker_selection)
            .copied()
    })
}

fn clamp_session_picker_to_filter(app: &mut App) {
    let count = session_picker_count(app);
    if let Some(chat) = app.chat_model_mut() {
        chat.clamp_session_picker_selection(count);
    }
}

fn pending_session_delete_id(app: &App) -> Option<Uuid> {
    app.chat_model()
        .and_then(|chat| chat.pending_session_delete)
}

fn has_text_input_modifiers(modifiers: crossterm::event::KeyModifiers) -> bool {
    use crossterm::event::KeyModifiers;
    modifiers.intersects(
        KeyModifiers::CONTROL
            | KeyModifiers::ALT
            | KeyModifiers::SUPER
            | KeyModifiers::HYPER
            | KeyModifiers::META,
    )
}

fn handle_session_delete_confirmation(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::KeyCode;

    let session_id = pending_session_delete_id(app)?;
    match key.code {
        KeyCode::Char('y') | KeyCode::Char('Y') if !has_text_input_modifiers(key.modifiers) => {
            app.delete_chat_session(session_id);
            Some(false)
        }
        KeyCode::Char('n') | KeyCode::Char('N') if !has_text_input_modifiers(key.modifiers) => {
            if let Some(chat) = app.chat_model_mut() {
                chat.pending_session_delete = None;
            }
            Some(false)
        }
        KeyCode::Esc => {
            if let Some(chat) = app.chat_model_mut() {
                chat.pending_session_delete = None;
            }
            Some(false)
        }
        _ => Some(false),
    }
}

fn handle_session_rename(app: &mut App, key: &crossterm::event::KeyEvent) -> Option<bool> {
    use crossterm::event::KeyCode;

    let rename_active = app
        .chat_model()
        .is_some_and(|chat| chat.session_rename.is_some());
    if !rename_active {
        return None;
    }

    match key.code {
        KeyCode::Esc => {
            if let Some(chat) = app.chat_model_mut() {
                chat.session_rename = None;
            }
        }
        KeyCode::Enter => {
            let Some((session_id, title)) = app.chat_model().and_then(|chat| {
                chat.session_rename
                    .as_ref()
                    .map(|rename| (rename.session_id, rename.input.clone()))
            }) else {
                return Some(false);
            };
            match app.session.store.rename_session(session_id, &title) {
                Ok(title) => {
                    app.connection.status_message = format!("Renamed conversation to \"{title}\".");
                    if let Some(chat) = app.chat_model_mut() {
                        chat.session_rename = None;
                        chat.notify_info(format!("Renamed conversation to \"{title}\"."));
                    }
                    clamp_session_picker_to_filter(app);
                }
                Err(error) => {
                    if let Some(chat) = app.chat_model_mut() {
                        if error.kind() == std::io::ErrorKind::InvalidInput {
                            chat.notify_warn("Conversation title cannot be blank.");
                        } else {
                            chat.notify_error(format!("Conversation rename failed: {error}"));
                        }
                    }
                }
            }
        }
        KeyCode::Backspace => {
            if let Some(rename) = app
                .chat_model_mut()
                .and_then(|chat| chat.session_rename.as_mut())
            {
                rename.backspace();
            }
        }
        KeyCode::Delete => {
            if let Some(rename) = app
                .chat_model_mut()
                .and_then(|chat| chat.session_rename.as_mut())
            {
                rename.delete();
            }
        }
        KeyCode::Left => {
            if let Some(rename) = app
                .chat_model_mut()
                .and_then(|chat| chat.session_rename.as_mut())
            {
                rename.move_left();
            }
        }
        KeyCode::Right => {
            if let Some(rename) = app
                .chat_model_mut()
                .and_then(|chat| chat.session_rename.as_mut())
            {
                rename.move_right();
            }
        }
        KeyCode::Home => {
            if let Some(rename) = app
                .chat_model_mut()
                .and_then(|chat| chat.session_rename.as_mut())
            {
                rename.move_home();
            }
        }
        KeyCode::End => {
            if let Some(rename) = app
                .chat_model_mut()
                .and_then(|chat| chat.session_rename.as_mut())
            {
                rename.move_end();
            }
        }
        KeyCode::Char(character) if !has_text_input_modifiers(key.modifiers) => {
            if let Some(rename) = app
                .chat_model_mut()
                .and_then(|chat| chat.session_rename.as_mut())
            {
                rename.insert_char(character);
            }
        }
        _ => {}
    }
    Some(false)
}

pub(super) fn handle_session_picker_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::{KeyCode, KeyModifiers};

    if !app
        .chat_model()
        .is_some_and(|chat| chat.show_session_picker)
    {
        return None;
    }

    if let Some(handled) = handle_session_delete_confirmation(app, key) {
        return Some(handled);
    }
    if let Some(handled) = handle_session_rename(app, key) {
        return Some(handled);
    }

    match key.code {
        KeyCode::Esc => {
            if let Some(chat) = app.chat_model_mut() {
                chat.show_session_picker = false;
                chat.session_picker_split = false;
                chat.session_rename = None;
            }
            Some(false)
        }
        KeyCode::F(2) => {
            clamp_session_picker_to_filter(app);
            if let Some(session_id) = selected_session_picker_id(app)
                && let Some(title) = app
                    .session
                    .store
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .map(|session| session.title.clone())
                && let Some(chat) = app.chat_model_mut()
            {
                chat.session_rename = Some(SessionRenameState::new(session_id, title));
            }
            Some(false)
        }
        KeyCode::Enter => {
            clamp_session_picker_to_filter(app);
            let split = key.modifiers.contains(KeyModifiers::CONTROL)
                || app
                    .chat_model()
                    .is_some_and(|chat| chat.session_picker_split);
            let session_id = selected_session_picker_id(app);
            if let Some(session_id) = session_id {
                if split {
                    app.switch_chat_session_in_split(session_id);
                } else {
                    app.switch_chat_session(session_id);
                }
            }
            Some(false)
        }
        KeyCode::Up => {
            let count = session_picker_count(app);
            if let Some(chat) = app.chat_model_mut()
                && count > 0
            {
                chat.session_picker_selection = if chat.session_picker_selection == 0 {
                    count - 1
                } else {
                    chat.session_picker_selection - 1
                };
            }
            Some(false)
        }
        KeyCode::Down => {
            let count = session_picker_count(app);
            if let Some(chat) = app.chat_model_mut()
                && count > 0
            {
                chat.session_picker_selection = (chat.session_picker_selection + 1) % count;
            }
            Some(false)
        }
        KeyCode::PageUp => {
            if let Some(chat) = app.chat_model_mut() {
                chat.session_picker_selection = chat.session_picker_selection.saturating_sub(5);
            }
            clamp_session_picker_to_filter(app);
            Some(false)
        }
        KeyCode::PageDown => {
            let count = session_picker_count(app);
            if let Some(chat) = app.chat_model_mut()
                && count > 0
            {
                chat.session_picker_selection = (chat.session_picker_selection + 5).min(count - 1);
            }
            Some(false)
        }
        KeyCode::Backspace => {
            if let Some(chat) = app.chat_model_mut() {
                chat.session_search.pop();
                chat.session_picker_selection = 0;
            }
            clamp_session_picker_to_filter(app);
            Some(false)
        }
        KeyCode::Char('d') if key.modifiers == KeyModifiers::CONTROL => {
            clamp_session_picker_to_filter(app);
            let session_id = selected_session_picker_id(app);
            if let Some(session_id) = session_id
                && let Some(chat) = app.chat_model_mut()
            {
                chat.pending_session_delete = Some(session_id);
            }
            Some(false)
        }
        KeyCode::Char(c) if !has_text_input_modifiers(key.modifiers) => {
            if let Some(chat) = app.chat_model_mut() {
                chat.session_search.push(c);
                chat.session_picker_selection = 0;
            }
            clamp_session_picker_to_filter(app);
            Some(false)
        }
        _ => Some(false),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{session_info_for_test, test_app, test_root};
    use super::*;
    use chrono::{TimeZone, Utc};
    use koteli_core::tool::ChatMessage;

    #[test]
    fn ctrl_enter_from_new_session_page_focuses_existing_session_without_split() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-ctrl-enter-duplicate-split");
        let mut app = test_app(&root);
        let session_id = app.session.store.create_session("Ask", "split-model");
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(session_id);
            tab.shell_session_id = Some(session_id);
        }
        let chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("blank tab");
        app.chat_workspace_mut()
            .unwrap()
            .add_and_focus_tab(None, chat);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            ),
            Some(false)
        );

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.tab_count(), 2);
        assert_eq!(workspace.visible_pane_count(), 1);
        assert_eq!(app.session.store.current_id, Some(session_id));
        assert!(!app.chat_model().unwrap().show_session_picker);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn enter_from_split_opens_selected_session_full_view_and_preserves_split() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::layout::Rect;

        let root = test_root("session-enter-from-split");
        let mut app = test_app(&root);
        let first_session = app.session.store.create_session("Ask", "first-model");
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(first_session);
            tab.shell_session_id = Some(first_session);
            tab.chat.send("first pane".into());
        }
        let second_session = app.session.store.create_session("Ask", "second-model");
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
        let third_session = app.session.store.create_session("Ask", "third-model");
        let third_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("third tab");
        app.chat_workspace_mut()
            .unwrap()
            .add_tab(Some(third_session), third_chat);
        let selection = app
            .chat_model()
            .unwrap()
            .session_picker_ids(&app.session.store.sessions)
            .iter()
            .position(|id| *id == third_session)
            .unwrap();
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = selection;
        }
        let selected = selected_session_picker_id(&app).unwrap();

        assert_eq!(
            handle_session_picker_key(&mut app, &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),),
            Some(false)
        );

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.visible_pane_count(), 1);
        assert_eq!(workspace.focused_tab().unwrap().session_id, Some(selected));
        assert_eq!(workspace.split_tab_groups()[0].len(), 2);
        assert_eq!(app.session.store.current_id, Some(selected));
        assert!(!app.chat_model().unwrap().show_session_picker);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ctrl_enter_from_saved_session_opens_selected_session_in_split() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-ctrl-enter-split");
        let mut app = test_app(&root);
        let first_session = app.session.store.create_session("Ask", "first-model");
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(first_session);
            tab.shell_session_id = Some(first_session);
            tab.chat.send("first pane".into());
        }
        let second_session = app.session.store.create_session("Ask", "second-model");
        let second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        app.chat_workspace_mut()
            .unwrap()
            .add_tab(Some(second_session), second_chat);
        let selection = app
            .chat_model()
            .unwrap()
            .session_picker_ids(&app.session.store.sessions)
            .iter()
            .position(|id| *id == second_session)
            .unwrap();
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = selection;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            ),
            Some(false)
        );

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.visible_pane_count(), 2);
        assert_eq!(
            workspace.focused_tab().unwrap().session_id,
            Some(second_session)
        );
        assert_eq!(workspace.focused_pane_tab_id(), workspace.focused_tab_id());
        assert_eq!(app.session.store.current_id, Some(second_session));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ctrl_enter_from_active_group_adds_a_standalone_session() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::layout::Rect;

        let root = test_root("session-ctrl-enter-add-group");
        let mut app = test_app(&root);
        let first_session = app.session.store.create_session("Ask", "first-model");
        let first_tab = app.chat_workspace().unwrap().focused_tab_id();
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(first_session);
            tab.shell_session_id = Some(first_session);
            tab.chat.send("first pane".into());
        }
        let second_session = app.session.store.create_session("Ask", "second-model");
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

        let third_session = app.session.store.create_session("Ask", "third-model");
        let third_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("third tab");
        let third_tab = app
            .chat_workspace_mut()
            .unwrap()
            .add_tab(Some(third_session), third_chat);
        let selection = app
            .chat_model()
            .unwrap()
            .session_picker_ids(&app.session.store.sessions)
            .iter()
            .position(|id| *id == third_session)
            .unwrap();
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = selection;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            ),
            Some(false)
        );

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.visible_pane_count(), 3);
        assert_eq!(
            workspace.split_tab_groups(),
            vec![vec![first_tab, second_tab, third_tab]]
        );
        assert_eq!(workspace.focused_tab_id(), third_tab);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ctrl_enter_split_overflow_focuses_tab_without_adding_pane() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::layout::Rect;

        let root = test_root("session-ctrl-enter-overflow");
        let mut app = test_app(&root);
        for _ in 0..3 {
            let chat = app
                .chat_model()
                .unwrap()
                .blank_with_current_defaults("extra tab");
            let tab_id = app.chat_workspace_mut().unwrap().add_tab(None, chat);
            assert!(
                app.chat_workspace_mut()
                    .unwrap()
                    .split_focused_with_tab(tab_id, Rect::new(0, 0, 120, 30))
            );
        }
        let session_id = app.session.store.create_session("Ask", "overflow-model");
        let chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("overflow tab");
        app.chat_workspace_mut()
            .unwrap()
            .add_tab(Some(session_id), chat);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.send("active pane".into());
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            ),
            Some(false)
        );

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.visible_pane_count(), 1);
        assert_eq!(workspace.split_tab_groups()[0].len(), 4);
        assert_eq!(workspace.tab_count(), 5);
        assert_eq!(app.session.store.current_id, Some(session_id));
        assert!(
            app.chat_workspace()
                .unwrap()
                .tabs()
                .iter()
                .flat_map(|tab| tab.chat.notifications.iter())
                .any(|notice| notice.text.contains("Split limit"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn session_picker_search_treats_j_and_k_as_text() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-search-jk");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)
            ),
            Some(false)
        );
        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)
            ),
            Some(false)
        );

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.session_search, "jk");
        assert_eq!(chat.session_picker_selection, 0);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn selected_session_picker_id_uses_filtered_results() {
        let root = test_root("session-filtered-enter");
        let mut app = test_app(&root);
        let older_id = Uuid::parse_str("01890abc-def0-7000-8000-000000000001").unwrap();
        let newer_id = Uuid::parse_str("01890abc-def0-7000-8000-000000000002").unwrap();
        app.session.store.sessions = vec![
            session_info_for_test(
                older_id,
                "Older matching session",
                "Ask",
                "old-model",
                Utc.with_ymd_and_hms(2026, 7, 3, 9, 0, 0).unwrap(),
            ),
            session_info_for_test(
                newer_id,
                "Newer other session",
                "Build",
                "new-model",
                Utc.with_ymd_and_hms(2026, 7, 4, 9, 0, 0).unwrap(),
            ),
        ];
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_search = "older".into();
            chat.session_picker_selection = 0;
        }

        assert_eq!(selected_session_picker_id(&app), Some(older_id));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn session_picker_plain_d_searches_and_ctrl_d_opens_delete_dialog() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-delete-key");
        let mut app = test_app(&root);
        let session_id = app.session.store.create_session("Ask", "delete-model");
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)
            ),
            Some(false)
        );

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.session_search, "d");
        assert!(chat.pending_session_delete.is_none());

        handle_session_picker_key(
            &mut app,
            &KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        );
        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)
            ),
            Some(false)
        );

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.pending_session_delete, Some(session_id));
        assert_eq!(chat.session_search, "");
        assert_eq!(app.session.store.sessions.len(), 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn session_delete_dialog_cancel_preserves_session() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-delete-cancel");
        let mut app = test_app(&root);
        let session_id = app.session.store.create_session("Ask", "delete-model");
        app.chat_model_mut().unwrap().show_session_picker = true;

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)
            ),
            Some(false)
        );
        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)
            ),
            Some(false)
        );

        assert_eq!(app.session.store.sessions.len(), 1);
        assert_eq!(app.session.store.sessions[0].id, session_id);
        let chat = app.chat_model().unwrap();
        assert!(chat.pending_session_delete.is_none());
        assert!(chat.show_session_picker);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn session_delete_dialog_confirms_filtered_selection() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-delete-filtered");
        let mut app = test_app(&root);
        std::fs::create_dir_all(app.session.store.sessions_dir()).unwrap();
        let older_id = Uuid::parse_str("01890abc-def0-7000-8000-000000000001").unwrap();
        let newer_id = Uuid::parse_str("01890abc-def0-7000-8000-000000000002").unwrap();
        app.session.store.sessions = vec![
            session_info_for_test(
                older_id,
                "Older matching session",
                "Ask",
                "old-model",
                Utc.with_ymd_and_hms(2026, 7, 3, 9, 0, 0).unwrap(),
            ),
            session_info_for_test(
                newer_id,
                "Newer other session",
                "Build",
                "new-model",
                Utc.with_ymd_and_hms(2026, 7, 4, 9, 0, 0).unwrap(),
            ),
        ];
        let background_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("background tab");
        app.chat_workspace_mut()
            .unwrap()
            .add_tab(Some(older_id), background_chat);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_search = "older".into();
            chat.session_picker_selection = 0;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)
            ),
            Some(false)
        );
        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)
            ),
            Some(false)
        );

        assert_eq!(
            app.session
                .store
                .sessions
                .iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            vec![newer_id]
        );
        let chat = app.chat_model().unwrap();
        assert!(chat.pending_session_delete.is_none());
        assert!(chat.show_session_picker);
        assert_eq!(chat.session_search, "older");
        assert_eq!(chat.session_picker_selection, 0);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn deleting_active_session_clears_chat_and_shell_focus() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-delete-active");
        let mut app = test_app(&root);
        let session_id = app.session.store.create_session("Ask", "active-model");
        {
            let workspace = app.chat_workspace_mut().unwrap();
            workspace.ide.show_terminal();
            let tab = workspace.focused_tab_mut().unwrap();
            tab.session_id = Some(session_id);
            tab.shell_session_id = Some(session_id);
        }
        app.shell.active_session = Some(session_id);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.messages.push(ChatMessage::user("active question"));
            chat.token_usage = 42;
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)
            ),
            Some(false)
        );
        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)
            ),
            Some(false)
        );

        assert_eq!(app.session.store.current_id, None);
        assert!(app.session.store.sessions.is_empty());
        assert_eq!(app.shell.active_session, None);
        let chat = app.chat_model().unwrap();
        assert!(chat.messages.is_empty());
        assert_eq!(chat.token_usage, 0);
        assert!(chat.pending_session_messages().is_empty());
        assert!(!chat.session_token_needs_sync());
        assert!(chat.show_session_picker);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn deleting_session_is_refused_while_agent_busy() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-delete-busy");
        let mut app = test_app(&root);
        let session_id = app.session.store.create_session("Ask", "busy-model");
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(session_id);
            tab.shell_session_id = Some(session_id);
        }
        {
            let chat = app.chat_model_mut().unwrap();
            chat.agent_busy = true;
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
        }

        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)
            ),
            Some(false)
        );
        assert_eq!(
            handle_session_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)
            ),
            Some(false)
        );

        assert_eq!(app.session.store.current_id, Some(session_id));
        assert_eq!(app.session.store.sessions.len(), 1);
        assert!(
            app.connection
                .status_message
                .contains("deleting conversations")
        );
        let chat = app.chat_model().unwrap();
        assert!(chat.pending_session_delete.is_none());
        assert!(chat.show_session_picker);
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("deleting conversations"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn f2_rename_saves_in_place_preserves_search_and_reclamps_filter() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-picker-rename");
        let mut app = test_app(&root);
        let session_id = app
            .session
            .store
            .try_create_session_with_title("Ask", "unit-model", "Old title")
            .unwrap();
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_search = "Old".into();
            chat.session_picker_selection = 0;
        }

        for key in [
            KeyCode::F(2),
            KeyCode::Home,
            KeyCode::Delete,
            KeyCode::Char('N'),
            KeyCode::Enter,
        ] {
            assert_eq!(
                handle_session_picker_key(&mut app, &KeyEvent::new(key, KeyModifiers::NONE)),
                Some(false)
            );
        }

        assert_eq!(
            app.session
                .store
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .unwrap()
                .title,
            "Nld title"
        );
        let chat = app.chat_model().unwrap();
        assert!(chat.show_session_picker);
        assert_eq!(chat.session_search, "Old");
        assert!(chat.session_rename.is_none());
        assert!(
            chat.session_picker_ids(&app.session.store.sessions)
                .is_empty()
        );
        assert_eq!(chat.session_picker_selection, 0);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn f2_rename_escape_cancels_without_closing_picker() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-picker-rename-cancel");
        let mut app = test_app(&root);
        app.session
            .store
            .try_create_session_with_title("Ask", "unit-model", "Keep me")
            .unwrap();
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_search = "Keep".into();
        }

        for key in [
            KeyCode::F(2),
            KeyCode::End,
            KeyCode::Char('!'),
            KeyCode::Esc,
        ] {
            assert_eq!(
                handle_session_picker_key(&mut app, &KeyEvent::new(key, KeyModifiers::NONE)),
                Some(false)
            );
        }

        assert_eq!(app.session.store.current_info().unwrap().title, "Keep me");
        let chat = app.chat_model().unwrap();
        assert!(chat.show_session_picker);
        assert!(chat.session_rename.is_none());
        assert_eq!(chat.session_search, "Keep");

        let _ = std::fs::remove_dir_all(root);
    }
}
