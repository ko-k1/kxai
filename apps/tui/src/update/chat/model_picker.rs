//! `/models`: open the model and thinking-level pane and drive it (I-043 S3,
//! I-082 S8), and `/model provider/model`, which chooses without it.

use crate::app::App;
use crate::model::chat::{ModelChoice, ModelPicker, picker_rows, recent_models};

/// How many recently chosen models the pane lists first.
const RECENT_MODELS: usize = 5;

/// Open the pane on the focused chat's current choice and ask the daemon
/// for every model its providers serve; the pane fills when they arrive.
pub(super) fn open_model_picker(app: &mut App) {
    let profiles = app.connection.daemon.get_agent_profiles().clone();
    let recent = {
        let mut sessions: Vec<_> = app.session.store.sessions.iter().collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        recent_models(
            sessions.iter().map(|session| session.model_id.as_deref()),
            RECENT_MODELS,
        )
    };
    let asked = app.request_model_list();
    let Some(chat) = app.chat_model_mut() else {
        return;
    };
    chat.clear_input();
    let role = chat.current_agent.profile_name();
    let rows = picker_rows(role, &chat.model_name, &profiles, &recent);
    chat.show_help = false;
    chat.show_agent_picker = false;
    chat.show_theme_picker = false;
    chat.theme_picker_items.clear();
    chat.show_session_picker = false;
    chat.pending_session_delete = None;
    let mut picker = ModelPicker::new(rows, &chat.model_choice, asked);
    if !asked {
        picker.catalog_failed("no daemon to list models from".to_owned());
    }
    chat.model_picker = Some(picker);
}

/// `/model provider/model`: choose that model for this chat at once.
pub(super) fn choose_named_model(app: &mut App, model: &str) {
    if koteli_protocol::split_model_id(model).is_none() {
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
            chat.notify_error(format!(
                "{model:?} is not provider/model; /models lists the models you can use."
            ));
        }
        return;
    }
    let Some(chat) = app.chat_model_mut() else {
        return;
    };
    chat.clear_input();
    let effort = chat.model_choice.effort;
    app.set_model_choice(ModelChoice::named(model.trim(), effort));
}

/// Keys while the pane is open: typing filters, Backspace edits the filter,
/// `↑`/`↓` pick the model, `←`/`→` the level, Enter applies, Esc clears the
/// filter, then closes.
pub(super) fn handle_model_picker_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::{KeyCode, KeyModifiers};

    let chat = app.chat_model_mut()?;
    let picker = chat.model_picker.as_mut()?;
    match key.code {
        KeyCode::Esc if !picker.query.is_empty() => {
            picker.query.clear();
            picker.selection = 0;
        }
        KeyCode::Esc => chat.model_picker = None,
        KeyCode::Up => picker.select_previous(),
        KeyCode::Down => picker.select_next(),
        KeyCode::Left => picker.lower_effort(),
        KeyCode::Right => picker.raise_effort(),
        KeyCode::Backspace => picker.pop_query(),
        // WHY letters filter rather than move: with every provider's models
        // listed, finding one by name is the pane's main use.
        KeyCode::Char(character)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            picker.push_query(character);
        }
        KeyCode::Enter => {
            if let Some(choice) = picker.choice() {
                chat.model_picker = None;
                app.set_model_choice(choice);
            }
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

    fn saved_model_id(app: &App, session_id: uuid::Uuid) -> Option<String> {
        app.session
            .store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .model_id
            .clone()
    }

    fn typed(app: &mut App, text: &str) {
        for character in text.chars() {
            assert_eq!(key(app, KeyCode::Char(character)), Some(false));
        }
    }

    fn catalog() -> koteli_protocol::ModelListResult {
        use koteli_protocol::{ModelListOrigin, ProviderModels, ProviderSource};
        koteli_protocol::ModelListResult {
            providers: vec![ProviderModels {
                provider: "groq".into(),
                source: ProviderSource::Login,
                default: false,
                models: vec!["llama-70b".into(), "qwen-32b".into()],
                origin: ModelListOrigin::Provider,
                error: None,
            }],
        }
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

        // A declared profile, found by typing, with its level.
        assert!(!handle_slash_command(&mut app, "/models"));
        typed(&mut app, "power");
        assert_eq!(key(&mut app, KeyCode::Right), Some(false));
        assert_eq!(key(&mut app, KeyCode::Right), Some(false));
        assert_eq!(key(&mut app, KeyCode::Enter), Some(false));
        let chat = app.chat_model().unwrap();
        assert!(chat.model_picker.is_none());
        assert_eq!(
            chat.model_choice,
            ModelChoice {
                profile: Some("powerful".into()),
                model: Some("large".into()),
                model_id: None,
                effort: Some(ReasoningEffort::High),
            }
        );
        assert_eq!(chat.model_display(), "large · high");
        assert_eq!(
            saved_choice(&app, session_id),
            (Some("powerful".into()), Some(ReasoningEffort::High))
        );

        // A provider's model, listed by the daemon, found by typing.
        assert!(!handle_slash_command(&mut app, "/models"));
        let current = app.chat_model().unwrap().model_choice.clone();
        app.chat_model_mut()
            .unwrap()
            .model_picker
            .as_mut()
            .unwrap()
            .add_catalog(&catalog(), &current);
        typed(&mut app, "qwen");
        // Esc first clears the filter, so typing again starts over.
        assert_eq!(key(&mut app, KeyCode::Esc), Some(false));
        assert!(app.chat_model().unwrap().model_picker.is_some());
        typed(&mut app, "groq qwen");
        assert_eq!(key(&mut app, KeyCode::Enter), Some(false));
        let chat = app.chat_model().unwrap();
        assert_eq!(chat.model_choice.model_id.as_deref(), Some("groq/qwen-32b"));
        assert_eq!(chat.model_choice.profile, None);
        assert_eq!(
            saved_model_id(&app, session_id).as_deref(),
            Some("groq/qwen-32b")
        );
        assert_eq!(saved_choice(&app, session_id).0, None);

        // Back to the agent's own model clears the record.
        assert!(!handle_slash_command(&mut app, "/models"));
        typed(&mut app, "agent");
        key(&mut app, KeyCode::Enter);
        assert_eq!(
            app.chat_model().unwrap().model_choice.model_id,
            None,
            "the agent row clears the named model"
        );
        assert_eq!(saved_model_id(&app, session_id), None);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_model_with_a_name_chooses_it_without_the_pane() {
        let root = test_root("model-picker-named");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(
            &mut app,
            "/model kilo/nvidia/nemotron:free"
        ));
        let chat = app.chat_model().unwrap();
        assert!(chat.model_picker.is_none());
        assert_eq!(
            chat.model_choice.model_id.as_deref(),
            Some("kilo/nvidia/nemotron:free")
        );

        assert!(!handle_slash_command(&mut app, "/model llama"));
        let chat = app.chat_model().unwrap();
        assert_eq!(
            chat.model_choice.model_id.as_deref(),
            Some("kilo/nvidia/nemotron:free"),
            "a name without a provider changes nothing"
        );
        let last = &chat.notifications.last().unwrap().text;
        assert!(last.contains("is not provider/model"), "{last}");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn without_a_daemon_the_pane_says_why_it_lists_no_models() {
        let root = test_root("model-picker-no-daemon");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/models"));

        let picker = app.chat_model().unwrap().model_picker.clone().unwrap();
        assert!(!picker.loading);
        assert_eq!(picker.problems, ["no daemon to list models from"]);
        // The agent's own row is still there to choose.
        assert!(picker.choice().is_some());

        let _ = std::fs::remove_dir_all(root);
    }
}
