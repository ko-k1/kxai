//! The `/preferences` (status bar) menu: rows that toggle what the status
//! bar shows for this run, and rows that change a saved TUI preference.

use crate::app::{App, TuiPreferences, persist_tui_preferences};

pub(super) fn handle_statusbar_preferences_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::KeyCode;

    if !app.overlay.preferences_open {
        return None;
    }
    const PREFERENCE_ROWS: usize = 9;
    match key.code {
        KeyCode::Esc => app.overlay.preferences_open = false,
        KeyCode::Up | KeyCode::Char('k') => {
            app.overlay.preferences_selection =
                (app.overlay.preferences_selection + PREFERENCE_ROWS - 1) % PREFERENCE_ROWS;
        }
        KeyCode::Down | KeyCode::Char('j') => {
            app.overlay.preferences_selection =
                (app.overlay.preferences_selection + 1) % PREFERENCE_ROWS;
        }
        KeyCode::Enter | KeyCode::Char(' ') => match app.overlay.preferences_selection {
            0 => app.overlay.show_cache = !app.overlay.show_cache,
            1 => app.overlay.show_spend = !app.overlay.show_spend,
            row => {
                let candidate = changed_preference(app.tui_preferences(), row);
                save_preferences_candidate(app, candidate);
            }
        },
        _ => {}
    }
    Some(false)
}

/// `preferences` with the saved setting on `/preferences` row `row` (2 on)
/// moved to its next value.
fn changed_preference(mut preferences: TuiPreferences, row: usize) -> TuiPreferences {
    match row {
        2 => preferences.render.fps = next_frame_rate(preferences.render.fps),
        3 => {
            preferences.render.synchronized_output = preferences.render.synchronized_output.next();
        }
        4 => preferences.mouse.mode = preferences.mouse.mode.next(),
        5 => preferences.copy.on_select = !preferences.copy.on_select,
        6 => preferences.copy.clipboard = preferences.copy.clipboard.next(),
        7 => preferences.ui.developer_mode = !preferences.ui.developer_mode,
        _ => preferences.ui.file_icons = preferences.ui.file_icons.next(),
    }
    preferences
}

fn next_frame_rate(current: u16) -> u16 {
    const FRAME_RATES: [u16; 7] = [10, 30, 60, 90, 120, 144, 240];
    FRAME_RATES
        .into_iter()
        .find(|candidate| *candidate > current)
        .unwrap_or(FRAME_RATES[0])
}

fn save_preferences_candidate(app: &mut App, candidate: TuiPreferences) {
    save_preferences_candidate_with(app, candidate, persist_tui_preferences);
}

fn save_preferences_candidate_with(
    app: &mut App,
    candidate: TuiPreferences,
    persist: impl FnOnce(&TuiPreferences) -> Result<(), String>,
) {
    match persist(&candidate) {
        Ok(()) => app.apply_tui_preferences(candidate),
        Err(error) => {
            if let Some(chat) = app.chat_model_mut() {
                chat.notify_error(format!("Failed to save preferences: {error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{test_app, test_root};
    use super::*;

    #[test]
    fn render_preferences_apply_only_after_successful_persistence() {
        use crate::app::SynchronizedOutputMode;

        let root = test_root("render-preferences-save");
        let mut app = test_app(&root);
        let original = app.tui_preferences();
        let candidate = TuiPreferences {
            render: crate::app::RenderPreferences {
                fps: 144,
                synchronized_output: SynchronizedOutputMode::On,
            },
            mouse: crate::app::MousePreferences {
                mode: crate::app::MouseMode::Off,
            },
            ..original
        };

        save_preferences_candidate_with(&mut app, candidate, |_| Err("disk full".into()));
        assert_eq!(app.tui_preferences(), original);
        assert!(
            app.chat_model()
                .unwrap()
                .notifications
                .last()
                .unwrap()
                .text
                .contains("disk full")
        );

        let generation = app.render.preferences_generation;
        save_preferences_candidate_with(&mut app, candidate, |_| Ok(()));
        assert_eq!(app.tui_preferences(), candidate);
        assert_eq!(
            app.render.preferences_generation,
            generation.wrapping_add(1)
        );
        assert_eq!(next_frame_rate(73), 90);
        assert_eq!(next_frame_rate(240), 10);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_developer_mode_row_toggles_it_and_the_rest_leave_it() {
        let off = TuiPreferences::default();
        let on = changed_preference(off, 7);
        assert!(on.ui.developer_mode);
        assert_eq!(on.ui.file_icons, off.ui.file_icons);
        assert_eq!(TuiPreferences { ui: off.ui, ..on }, off);
        assert!(!changed_preference(on, 7).ui.developer_mode);
        for row in (2..7).chain([8]) {
            assert!(!changed_preference(off, row).ui.developer_mode, "row {row}");
        }
    }

    #[test]
    fn the_last_preferences_row_cycles_file_icons_and_the_rest_leave_them() {
        use crate::app::FileIcons;
        let nerd = TuiPreferences::default();
        assert_eq!(nerd.ui.file_icons, FileIcons::Nerd, "nerd is the default");
        let plain = changed_preference(nerd, 8);
        assert_eq!(plain.ui.file_icons, FileIcons::Plain);
        assert_eq!(
            TuiPreferences {
                ui: nerd.ui,
                ..plain
            },
            nerd
        );
        assert!(!plain.ui.developer_mode);
        let text = changed_preference(plain, 8);
        assert_eq!(text.ui.file_icons, FileIcons::Text);
        assert_eq!(changed_preference(text, 8).ui.file_icons, FileIcons::Nerd);
        for row in 2..8 {
            assert_eq!(
                changed_preference(nerd, row).ui.file_icons,
                FileIcons::Nerd,
                "row {row}"
            );
        }
    }
}
