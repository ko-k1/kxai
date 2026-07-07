use uuid::Uuid;

use crate::app::App;

pub(super) fn session_picker_ids(app: &App) -> Vec<Uuid> {
    app.chat_model
        .as_ref()
        .map(|chat| chat.session_picker_ids(&app.session_store.sessions))
        .unwrap_or_else(|| {
            let mut sessions: Vec<_> = app.session_store.sessions.iter().collect();
            sessions.sort_by_key(|info| info.updated_at);
            sessions.reverse();
            sessions.into_iter().map(|info| info.id).collect()
        })
}

fn session_picker_count(app: &App) -> usize {
    app.chat_model
        .as_ref()
        .map(|chat| chat.session_picker_ids(&app.session_store.sessions).len())
        .unwrap_or(0)
}

fn selected_session_picker_id(app: &App) -> Option<Uuid> {
    app.chat_model.as_ref().and_then(|chat| {
        chat.session_picker_ids(&app.session_store.sessions)
            .get(chat.session_picker_selection)
            .copied()
    })
}

fn clamp_session_picker_to_filter(app: &mut App) {
    let count = session_picker_count(app);
    if let Some(chat) = app.chat_model.as_mut() {
        chat.clamp_session_picker_selection(count);
    }
}

pub(super) fn handle_session_picker_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::{KeyCode, KeyModifiers};

    if !app
        .chat_model
        .as_ref()
        .is_some_and(|chat| chat.show_session_picker)
    {
        return None;
    }

    match key.code {
        KeyCode::Esc => {
            if let Some(chat) = app.chat_model.as_mut() {
                chat.show_session_picker = false;
            }
            Some(false)
        }
        KeyCode::Enter => {
            clamp_session_picker_to_filter(app);
            let session_id = selected_session_picker_id(app);
            if let Some(session_id) = session_id {
                app.switch_chat_session(session_id);
            }
            Some(false)
        }
        KeyCode::Up => {
            let count = session_picker_count(app);
            if let Some(chat) = app.chat_model.as_mut()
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
            if let Some(chat) = app.chat_model.as_mut()
                && count > 0
            {
                chat.session_picker_selection = (chat.session_picker_selection + 1) % count;
            }
            Some(false)
        }
        KeyCode::PageUp => {
            if let Some(chat) = app.chat_model.as_mut() {
                chat.session_picker_selection = chat.session_picker_selection.saturating_sub(5);
            }
            clamp_session_picker_to_filter(app);
            Some(false)
        }
        KeyCode::PageDown => {
            let count = session_picker_count(app);
            if let Some(chat) = app.chat_model.as_mut()
                && count > 0
            {
                chat.session_picker_selection = (chat.session_picker_selection + 5).min(count - 1);
            }
            Some(false)
        }
        KeyCode::Backspace => {
            if let Some(chat) = app.chat_model.as_mut() {
                chat.session_search.pop();
                chat.session_picker_selection = 0;
            }
            clamp_session_picker_to_filter(app);
            Some(false)
        }
        KeyCode::Char(c)
            if !key.modifiers.intersects(
                KeyModifiers::CONTROL
                    | KeyModifiers::ALT
                    | KeyModifiers::SUPER
                    | KeyModifiers::HYPER
                    | KeyModifiers::META,
            ) =>
        {
            if let Some(chat) = app.chat_model.as_mut() {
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

    #[test]
    fn session_picker_search_treats_j_and_k_as_text() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-search-jk");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model.as_mut().unwrap();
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

        let chat = app.chat_model.as_ref().unwrap();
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
        app.session_store.sessions = vec![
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
            let chat = app.chat_model.as_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_search = "older".into();
            chat.session_picker_selection = 0;
        }

        assert_eq!(selected_session_picker_id(&app), Some(older_id));

        let _ = std::fs::remove_dir_all(root);
    }
}
