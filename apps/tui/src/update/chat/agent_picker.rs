use crate::app::App;
use crate::model::chat::{AgentType, ChatModel};

pub(super) fn normal_chat_tab_agent(chat: &ChatModel) -> Option<AgentType> {
    if chat.input.starts_with('/')
        || chat.agent_busy
        || chat.show_help
        || chat.show_agent_picker
        || chat.model_picker.is_some()
        || chat.show_theme_picker
        || chat.show_session_picker
    {
        return None;
    }

    Some(chat.current_agent.next_in_rotation())
}

pub(super) fn handle_agent_picker_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::KeyCode;

    if !app.chat_model().is_some_and(|chat| chat.show_agent_picker) {
        return None;
    }

    let len = AgentType::list().len();
    match key.code {
        KeyCode::Esc => {
            if let Some(chat) = app.chat_model_mut() {
                chat.show_agent_picker = false;
            }
            Some(false)
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if let Some(chat) = app.chat_model_mut() {
                chat.agent_picker_selection = (chat.agent_picker_selection + len - 1) % len;
            }
            Some(false)
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if let Some(chat) = app.chat_model_mut() {
                chat.agent_picker_selection = (chat.agent_picker_selection + 1) % len;
            }
            Some(false)
        }
        KeyCode::Enter => {
            let selection = app.chat_model().map(|chat| chat.agent_picker_selection);
            if let Some(idx) = selection
                && let Some(&agent) = AgentType::list().get(idx)
            {
                app.switch_active_agent(agent);
            }
            if let Some(chat) = app.chat_model_mut() {
                chat.show_agent_picker = false;
            }
            Some(false)
        }
        _ => Some(false),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{test_app, test_root};
    use super::*;
    use std::sync::Arc;

    use koteli_core::chat::ChatConfig;

    #[test]
    fn normal_chat_tab_agent_rotates_only_in_normal_chat_state() {
        let backend = Arc::new(super::super::test_support::NoopBackend);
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

        chat.show_theme_picker = true;
        assert_eq!(normal_chat_tab_agent(&chat), None);
        chat.show_theme_picker = false;

        chat.show_session_picker = true;
        assert_eq!(normal_chat_tab_agent(&chat), None);
        chat.show_session_picker = false;

        chat.agent_busy = true;
        assert_eq!(normal_chat_tab_agent(&chat), None);
    }

    #[test]
    fn agent_picker_accepts_j_and_k_navigation() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("agent-picker-vim");
        let mut app = test_app(&root);
        app.chat_model_mut().unwrap().show_agent_picker = true;

        assert_eq!(
            handle_agent_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)
            ),
            Some(false)
        );
        assert_eq!(app.chat_model().unwrap().agent_picker_selection, 1);

        assert_eq!(
            handle_agent_picker_key(
                &mut app,
                &KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)
            ),
            Some(false)
        );
        assert_eq!(app.chat_model().unwrap().agent_picker_selection, 0);

        let _ = std::fs::remove_dir_all(root);
    }
}
