//! Terminal-style composer keys: readline editing, `Ctrl+R` history search,
//! and `Ctrl+N`/`Ctrl+P` in the slash and mention lists.
//!
//! WHY only free keys: the user kept `Ctrl+W/B/F/G/H/J/K/L` as workspace
//! shortcuts, so their readline meanings are not bound here.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;
use crate::model::chat::ChatModel;

/// `Ctrl+N`/`Ctrl+P` move the highlight of an open slash or mention list,
/// before `Ctrl+N` can open a new tab. `true` when the key was used.
pub(super) fn handle_list_navigation_key(app: &mut App, key: &KeyEvent) -> bool {
    if key.modifiers != KeyModifiers::CONTROL
        || !matches!(key.code, KeyCode::Char('n') | KeyCode::Char('p'))
        || app.shell_input_active()
        || app.sidebar_input_active()
    {
        return false;
    }
    let Some(chat) = app.chat_model_mut() else {
        return false;
    };
    if chat.pending_confirmation.is_some() || chat.history_search.is_some() {
        return false;
    }
    let down = key.code == KeyCode::Char('n');
    if chat.mention_picker_active() {
        if down {
            chat.mention_selection_down();
        } else {
            chat.mention_selection_up();
        }
        return true;
    }
    if chat.input.starts_with('/') {
        let count = chat.slash_cmd_count();
        if down {
            chat.slash_selection_down(count);
        } else {
            chat.slash_selection_up(count);
        }
        return true;
    }
    false
}

/// Keys while a `Ctrl+R` search is open: typing narrows it, `Ctrl+R` or `↑`
/// steps to an older match and `↓` to a newer one, Backspace widens it, Esc restores the draft, and any
/// other key keeps the match and then acts as usual. `true` when the key was
/// used up by the search.
pub(super) fn handle_history_search_key(chat: &mut ChatModel, key: &KeyEvent) -> bool {
    if chat.history_search.is_none() {
        return false;
    }
    let plain = !key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    match key.code {
        KeyCode::Char('r') if key.modifiers == KeyModifiers::CONTROL => chat.history_search_step(),
        KeyCode::Up if key.modifiers.is_empty() => chat.history_search_step(),
        KeyCode::Down if key.modifiers.is_empty() => chat.history_search_newer(),
        KeyCode::Char(ch) if plain => chat.history_search_push(ch),
        KeyCode::Backspace => chat.history_search_pop(),
        KeyCode::Esc => chat.history_search_cancel(),
        // WHY Enter keeps the match without sending: the draft can still be
        // read and edited; a second Enter sends it.
        KeyCode::Enter | KeyCode::Tab => chat.history_search_accept(),
        _ => {
            chat.history_search_accept();
            return false;
        }
    }
    true
}

/// What a readline key did to the composer.
pub(super) enum Edited {
    /// Not a readline key.
    No,
    Yes,
    /// Edited, and the edit opened the mention picker.
    OpenedMentions,
}

/// Readline editing keys the workspace leaves free.
pub(super) fn handle_readline_key(chat: &mut ChatModel, key: &KeyEvent) -> Edited {
    let control = key.modifiers == KeyModifiers::CONTROL;
    let alt = key.modifiers == KeyModifiers::ALT;
    match key.code {
        KeyCode::Char('a') if control => chat.cursor_line_start(),
        KeyCode::Home if key.modifiers.is_empty() => chat.cursor_line_start(),
        KeyCode::Char('e') if control => chat.cursor_line_end(),
        KeyCode::End if key.modifiers.is_empty() => chat.cursor_line_end(),
        KeyCode::Char('u') if control => chat.kill_to_line_start(),
        KeyCode::Char('d') if control => chat.delete_after_cursor(),
        KeyCode::Delete if key.modifiers.is_empty() => chat.delete_after_cursor(),
        KeyCode::Char('t') if control => chat.transpose_chars(),
        KeyCode::Char('y') if control => {
            return if chat.yank() {
                Edited::OpenedMentions
            } else {
                Edited::Yes
            };
        }
        KeyCode::Char('r') if control => chat.history_search_step(),
        KeyCode::Char('b') if alt => chat.cursor_word_left(),
        KeyCode::Left if control => chat.cursor_word_left(),
        KeyCode::Char('f') if alt => chat.cursor_word_right(),
        KeyCode::Right if control => chat.cursor_word_right(),
        KeyCode::Backspace if control || alt => chat.kill_word_before(),
        KeyCode::Char('d') if alt => chat.kill_word_after(),
        _ => return Edited::No,
    }
    Edited::Yes
}

#[cfg(test)]
mod tests {
    use super::super::on_key;
    use super::super::test_support::{test_app, test_root};
    use super::*;

    fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        // WHY reset: two keys within 50 ms read as a paste.
        app.chat_model_mut().unwrap().last_key_time = None;
        assert!(!on_key(app, &KeyEvent::new(code, modifiers)));
    }

    fn type_text(app: &mut App, text: &str) {
        for ch in text.chars() {
            press(app, KeyCode::Char(ch), KeyModifiers::NONE);
        }
    }

    fn input(app: &App) -> (String, usize) {
        let chat = app.chat_model().unwrap();
        (chat.input.clone(), chat.cursor)
    }

    #[test]
    fn readline_keys_edit_the_composer_instead_of_typing_letters() {
        let root = test_root("readline-keys");
        let mut app = test_app(&root);
        type_text(&mut app, "fix the bug");

        press(&mut app, KeyCode::Char('b'), KeyModifiers::ALT);
        assert_eq!(input(&app), ("fix the bug".into(), 8));
        press(&mut app, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(input(&app).1, 4);
        press(&mut app, KeyCode::Char('f'), KeyModifiers::ALT);
        assert_eq!(input(&app).1, 7);
        press(&mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(input(&app).1, 0);
        press(&mut app, KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(input(&app).1, 11);
        press(&mut app, KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(input(&app), ("fix the ".into(), 8));
        press(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(input(&app), (String::new(), 0));
        press(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert_eq!(input(&app), ("fix the ".into(), 8));
        press(&mut app, KeyCode::Home, KeyModifiers::NONE);
        press(&mut app, KeyCode::Char('d'), KeyModifiers::ALT);
        assert_eq!(input(&app), (" the ".into(), 0));
        press(&mut app, KeyCode::Delete, KeyModifiers::NONE);
        assert_eq!(input(&app), ("the ".into(), 0));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ctrl_r_searches_sent_inputs_and_keeps_workspace_keys() {
        let root = test_root("readline-history-search");
        let mut app = test_app(&root);
        app.chat_model_mut().unwrap().input_history.extend([
            "explain the scheduler".to_string(),
            "run the tests".to_string(),
        ]);
        type_text(&mut app, "draft");

        press(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(app.chat_model().unwrap().history_search.is_some());
        type_text(&mut app, "sched");
        assert_eq!(input(&app).0, "explain the scheduler");
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.chat_model().unwrap().history_search.is_none());
        assert_eq!(input(&app).0, "draft");

        press(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        type_text(&mut app, "tests");
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        let chat = app.chat_model().unwrap();
        assert!(chat.history_search.is_none());
        assert_eq!(chat.input, "run the tests", "Enter keeps the match unsent");

        // Workspace keys keep their meaning: they are not readline edits here.
        let chat = app.chat_model_mut().unwrap();
        for letter in ['w', 'k', 'b', 'f', 'g', 'h', 'j', 'l', 'n'] {
            assert!(
                matches!(
                    handle_readline_key(
                        chat,
                        &KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL)
                    ),
                    Edited::No
                ),
                "Ctrl+{letter}"
            );
        }
        assert_eq!(chat.input, "run the tests");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn arrows_move_through_the_search_matches_while_it_is_open() {
        let root = test_root("readline-history-arrows");
        let mut app = test_app(&root);
        app.chat_model_mut().unwrap().input_history.extend([
            "cargo test".to_string(),
            "git status".to_string(),
            "cargo build".to_string(),
        ]);

        press(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(input(&app).0, "cargo build", "Up picks the newest");
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(input(&app).0, "git status");
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(input(&app).0, "cargo test", "the oldest is the end");
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(input(&app).0, "git status");
        assert!(
            app.chat_model().unwrap().history_search.is_some(),
            "the arrows keep the search open"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ctrl_n_and_ctrl_p_move_the_slash_highlight_instead_of_opening_a_tab() {
        let root = test_root("readline-slash-nav");
        let mut app = test_app(&root);
        let tabs = app.chat_workspace().unwrap().tab_count();
        type_text(&mut app, "/re");

        press(&mut app, KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(app.chat_model().unwrap().slash_selection, 1);
        press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert_eq!(app.chat_model().unwrap().slash_selection, 0);
        assert_eq!(app.chat_workspace().unwrap().tab_count(), tabs);

        let _ = std::fs::remove_dir_all(root);
    }
}
