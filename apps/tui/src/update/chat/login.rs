//! `/login` and `/logout`: log in to a model provider from the TUI, as
//! `koteli-cli login` does (I-082 S8b).

use koteli_application::provider_login;

use crate::app::App;
use crate::model::chat::{LoginAction, LoginChoice, LoginPane};

/// Open the login pane (`logout`: the logout pane) over the presets and the
/// logins kept in the app's login directory.
pub(super) fn open_login_pane(app: &mut App, logout: bool) {
    let dir = app.connection.login_dir.clone();
    let remote = app.connection.remote.clone();
    let Some(chat) = app.chat_model_mut() else {
        return;
    };
    chat.clear_input();
    let Some(dir) = dir else {
        chat.notify_error("No home directory is known, so there is nowhere to keep a login.");
        return;
    };
    let logged_in = match provider_login::logged_in_in(&dir) {
        Ok(logged_in) => logged_in,
        Err(error) => {
            chat.notify_error(format!("The logins cannot be read: {error}"));
            return;
        }
    };
    let mut pane = if logout {
        if logged_in.is_empty() {
            chat.notify_info("Not logged in to any provider; /login adds one.");
            return;
        }
        LoginPane::logout(
            logged_in
                .iter()
                .map(|entry| LoginChoice {
                    name: entry.provider.clone(),
                    needs_key: entry.has_key,
                    default_base_url: entry.base_url.clone(),
                    logged_in: true,
                })
                .collect(),
        )
    } else {
        LoginPane::login(
            provider_login::known_providers()
                .into_iter()
                .map(|known| LoginChoice {
                    logged_in: logged_in.iter().any(|entry| entry.provider == known.name),
                    name: known.name,
                    needs_key: known.needs_key,
                    default_base_url: Some(known.default_base_url),
                })
                .collect(),
        )
    };
    // WHY say so: the file is this machine's, and a remote daemon reads the
    // logins on its own machine (ADR-0016).
    pane.note = remote.map(|name| {
        format!("Kept on this machine; the remote daemon {name} reads its own logins.")
    });
    chat.show_help = false;
    chat.show_agent_picker = false;
    chat.model_picker = None;
    chat.show_theme_picker = false;
    chat.show_session_picker = false;
    chat.login_pane = Some(pane);
}

/// `/logout <provider>`: forget it without the pane.
pub(super) fn logout_named(app: &mut App, provider: &str) {
    if let Some(chat) = app.chat_model_mut() {
        chat.clear_input();
    }
    apply(
        app,
        LoginAction::Logout {
            provider: provider.trim().to_owned(),
        },
    );
}

/// Keys while the pane is open; `Some(false)` as every pane, since `true`
/// would quit the app.
pub(super) fn handle_login_key(app: &mut App, key: &crossterm::event::KeyEvent) -> Option<bool> {
    use crossterm::event::{KeyCode, KeyModifiers};

    let chat = app.chat_model_mut()?;
    let pane = chat.login_pane.as_mut()?;
    let action = match key.code {
        KeyCode::Esc => {
            if pane.escape() {
                chat.login_pane = None;
            }
            None
        }
        KeyCode::Up | KeyCode::BackTab => {
            pane.up();
            None
        }
        KeyCode::Down | KeyCode::Tab => {
            pane.down();
            None
        }
        KeyCode::Backspace => {
            pane.backspace();
            None
        }
        KeyCode::Char(character)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            pane.type_char(character);
            None
        }
        KeyCode::Enter => pane.enter(),
        _ => None,
    };
    if let Some(action) = action {
        apply(app, action);
    }
    Some(false)
}

/// Keep the login or forget it, closing the pane on success and showing why
/// not in it otherwise.
fn apply(app: &mut App, action: LoginAction) {
    let Some(dir) = app.connection.login_dir.clone() else {
        return;
    };
    let (result, done) = match &action {
        LoginAction::Login {
            provider,
            key,
            base_url,
        } => (
            provider_login::login_in(&dir, provider, key.as_deref(), base_url.as_deref()),
            format!("Logged in to {provider}. /models lists its models."),
        ),
        LoginAction::Logout { provider } => (
            provider_login::logout_in(&dir, provider),
            format!("Logged out of {provider}."),
        ),
    };
    let Some(chat) = app.chat_model_mut() else {
        return;
    };
    match result {
        Ok(()) => {
            chat.login_pane = None;
            chat.notify_info(done);
        }
        Err(error) => match chat.login_pane.as_mut() {
            Some(pane) => pane.error = Some(error.to_string()),
            None => chat.notify_error(error.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::super::handle_slash_command;
    use super::super::test_support::{test_app, test_root};
    use super::*;

    fn key(app: &mut App, code: KeyCode) {
        assert_eq!(
            handle_login_key(app, &KeyEvent::new(code, KeyModifiers::NONE)),
            Some(false)
        );
    }

    fn typed(app: &mut App, text: &str) {
        text.chars()
            .for_each(|character| key(app, KeyCode::Char(character)));
    }

    fn last_notice(app: &App) -> String {
        app.chat_model()
            .unwrap()
            .notifications
            .last()
            .unwrap()
            .text
            .clone()
    }

    #[test]
    fn login_keeps_a_key_without_showing_it_and_logout_forgets_it() {
        let root = test_root("login-pane");
        let mut app = test_app(&root);
        let dir = root.join("koteli-home");
        app.connection.login_dir = Some(dir.clone());

        assert!(!handle_slash_command(&mut app, "/login"));
        typed(&mut app, "groq");
        key(&mut app, KeyCode::Enter);
        typed(&mut app, "sk-test");
        let pane = app.chat_model().unwrap().login_pane.clone().unwrap();
        assert!(matches!(
            pane.step,
            crate::model::chat::LoginStep::Fill { .. }
        ));
        key(&mut app, KeyCode::Enter);

        assert!(app.chat_model().unwrap().login_pane.is_none());
        assert!(
            last_notice(&app).contains("Logged in to groq"),
            "{}",
            last_notice(&app)
        );
        assert!(!last_notice(&app).contains("sk-test"));
        let kept = provider_login::logged_in_in(&dir).unwrap();
        assert_eq!(kept.len(), 1);
        assert!(kept[0].has_key);

        assert!(!handle_slash_command(&mut app, "/logout"));
        key(&mut app, KeyCode::Enter);
        assert!(provider_login::logged_in_in(&dir).unwrap().is_empty());
        assert!(last_notice(&app).contains("Logged out of groq"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_refused_login_stays_open_with_the_reason() {
        let root = test_root("login-pane-refused");
        let mut app = test_app(&root);
        app.connection.login_dir = Some(root.join("koteli-home"));

        assert!(!handle_slash_command(&mut app, "/login"));
        typed(&mut app, "openai");
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter);

        let pane = app.chat_model().unwrap().login_pane.clone().unwrap();
        assert_eq!(pane.error.as_deref(), Some("'openai' needs an API key"));
        // Esc: back to the list, clear the filter, close.
        for _ in 0..3 {
            key(&mut app, KeyCode::Esc);
        }
        assert!(app.chat_model().unwrap().login_pane.is_none());

        assert!(!handle_slash_command(&mut app, "/logout nobody"));
        assert!(
            app.chat_model()
                .unwrap()
                .notifications
                .iter()
                .any(|notice| notice.text.contains("not logged in to 'nobody'"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn without_a_login_directory_nothing_is_written() {
        let root = test_root("login-pane-no-dir");
        let mut app = test_app(&root);
        app.connection.login_dir = None;

        assert!(!handle_slash_command(&mut app, "/login"));

        assert!(app.chat_model().unwrap().login_pane.is_none());
        assert!(last_notice(&app).contains("nowhere to keep a login"));
        let _ = std::fs::remove_dir_all(root);
    }
}
