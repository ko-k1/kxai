//! `/models`: open the model and thinking-level pane and drive it (I-043 S3).

use crate::app::App;
use crate::model::chat::{ModelPicker, picker_rows};

/// Open the pane on the focused chat's current choice, or say why it cannot
/// open when the daemon does not honor overrides.
pub(super) fn open_model_picker(app: &mut App) {
    let profiles = app.connection.daemon.get_agent_profiles().clone();
    let Some(chat) = app.chat_model_mut() else {
        return;
    };
    chat.clear_input();
    let role = chat.current_agent.profile_name();
    match picker_rows(role, &chat.model_name, &profiles) {
        Some(rows) => {
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            chat.show_session_picker = false;
            chat.pending_session_delete = None;
            chat.model_picker = Some(ModelPicker::new(rows, &chat.model_choice));
        }
        None => {
            let model = match chat.model_display() {
                model if model.is_empty() => "unknown until the first answer".to_string(),
                model => model,
            };
            chat.notify_info(format!(
                "Model: {model} (agent {}). This daemon cannot switch models per chat; update kotelid, or switch profiles with /agent.",
                chat.current_agent.name()
            ));
        }
    }
}

/// Keys while the pane is open: `↑`/`↓` (or `k`/`j`) pick the model, `←`/`→`
/// (or `h`/`l`) the level, Enter applies, Esc closes.
pub(super) fn handle_model_picker_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::KeyCode;

    let chat = app.chat_model_mut()?;
    let picker = chat.model_picker.as_mut()?;
    match key.code {
        KeyCode::Esc => chat.model_picker = None,
        KeyCode::Up | KeyCode::Char('k') => picker.select_previous(),
        KeyCode::Down | KeyCode::Char('j') => picker.select_next(),
        KeyCode::Left | KeyCode::Char('h') => picker.lower_effort(),
        KeyCode::Right | KeyCode::Char('l') => picker.raise_effort(),
        KeyCode::Enter => {
            let choice = picker.choice();
            chat.model_picker = None;
            app.set_model_choice(choice);
        }
        _ => {}
    }
    // WHY `false`: `true` would quit the app (clients rule); the pane owns
    // every key while it is open.
    Some(false)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use koteli_protocol::AgentProfileEntry;
    use koteli_shared::reasoning::ReasoningEffort;

    use super::super::handle_slash_command;
    use super::super::test_support::{test_app, test_root};
    use super::*;
    use crate::daemon::DaemonHandle;
    use crate::model::chat::ModelChoice;

    fn entry(model: &str, reasoning: Option<Vec<ReasoningEffort>>) -> AgentProfileEntry {
        AgentProfileEntry {
            name: model.into(),
            description: String::new(),
            provider: "openai".into(),
            model: model.into(),
            context_window: None,
            tool_permissions: Default::default(),
            reasoning,
        }
    }

    fn key(app: &mut App, code: KeyCode) -> Option<bool> {
        handle_model_picker_key(app, &KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn saved_choice(
        app: &App,
        session_id: uuid::Uuid,
    ) -> (Option<String>, Option<ReasoningEffort>) {
        let saved = app
            .session
            .store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap();
        (saved.model_profile.clone(), saved.reasoning_effort)
    }

    #[test]
    fn models_opens_the_pane_and_enter_applies_and_records_the_choice() {
        let root = test_root("model-picker-apply");
        let mut app = test_app(&root);
        app.connection.daemon = DaemonHandle::with_test_profiles(HashMap::from([(
            "powerful".to_string(),
            entry(
                "large",
                Some(vec![ReasoningEffort::Low, ReasoningEffort::High]),
            ),
        )]));
        let session_id = app
            .session
            .store
            .try_create_session_with_title("Ask", "unit-model", "Saved")
            .unwrap();
        app.chat_workspace_mut()
            .unwrap()
            .focused_tab_mut()
            .unwrap()
            .session_id = Some(session_id);

        for command in ["/models", "/model", "/effort", "/variants"] {
            assert!(!handle_slash_command(&mut app, command));
            assert!(
                app.chat_model().unwrap().model_picker.is_some(),
                "{command}"
            );
            assert_eq!(key(&mut app, KeyCode::Esc), Some(false));
            assert!(
                app.chat_model().unwrap().model_picker.is_none(),
                "{command}"
            );
        }

        assert!(!handle_slash_command(&mut app, "/models"));
        // Row 0 is the agent's own model; row 1 is `powerful`.
        assert_eq!(key(&mut app, KeyCode::Down), Some(false));
        assert_eq!(key(&mut app, KeyCode::Right), Some(false));
        assert_eq!(key(&mut app, KeyCode::Char('l')), Some(false));
        assert_eq!(key(&mut app, KeyCode::Enter), Some(false));

        let chat = app.chat_model().unwrap();
        assert!(chat.model_picker.is_none());
        assert_eq!(
            chat.model_choice,
            ModelChoice {
                profile: Some("powerful".into()),
                model: Some("large".into()),
                effort: Some(ReasoningEffort::High),
            }
        );
        assert_eq!(chat.model_display(), "large · high");
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text == "Model: large · high. It answers from the next turn."),
            "{:?}",
            chat.notifications
                .iter()
                .map(|notice| &notice.text)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            saved_choice(&app, session_id),
            (Some("powerful".into()), Some(ReasoningEffort::High))
        );

        // Back to the agent's own model clears the record.
        assert!(!handle_slash_command(&mut app, "/models"));
        key(&mut app, KeyCode::Up);
        key(&mut app, KeyCode::Enter);
        assert_eq!(
            app.chat_model().unwrap().model_choice,
            ModelChoice::default()
        );
        assert_eq!(saved_choice(&app, session_id), (None, None));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_older_daemon_gets_a_notice_instead_of_the_pane() {
        let root = test_root("model-picker-older-daemon");
        let mut app = test_app(&root);
        app.connection.daemon = DaemonHandle::with_test_profiles(HashMap::from([(
            "powerful".to_string(),
            entry("large", None),
        )]));

        assert!(!handle_slash_command(&mut app, "/models"));

        let chat = app.chat_model().unwrap();
        assert!(chat.model_picker.is_none());
        let last = &chat.notifications.last().unwrap().text;
        assert!(last.contains("cannot switch models per chat"), "{last}");
        // Keys go back to the chat: the pane handler declines them.
        assert_eq!(key(&mut app, KeyCode::Enter), None);

        let _ = std::fs::remove_dir_all(root);
    }
}
