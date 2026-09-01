mod agent_picker;
mod confirmation;
mod session_picker;
mod shell_trigger;
mod slash;
#[cfg(test)]
mod test_support;

use std::time::{Duration, Instant};

use crate::app::{App, RenderPreferences, persist_render_preferences};
use crate::model::Mode;
use crate::model::chat::{SpatialDirection, matching_slash_commands};

use agent_picker::{handle_agent_picker_key, normal_chat_tab_agent};
use confirmation::handle_confirmation_key;
use session_picker::handle_session_picker_key;
use shell_trigger::{is_control_c_key, should_open_shell_from_key};
use slash::{handle_slash_command, handle_theme_picker_key, tick_theme_picker};

pub fn tick(app: &mut App) -> bool {
    let notifications_before = app
        .chat_workspace()
        .map(|workspace| {
            workspace
                .tabs()
                .iter()
                .map(|tab| tab.chat.notifications.len())
                .sum::<usize>()
        })
        .unwrap_or(0);
    let theme_changed = tick_theme_picker(app);
    app.poll_chat_compactions();
    let notifications_after = app
        .chat_workspace()
        .map(|workspace| {
            workspace
                .tabs()
                .iter()
                .map(|tab| tab.chat.notifications.len())
                .sum::<usize>()
        })
        .unwrap_or(0);
    theme_changed || notifications_before != notifications_after
}

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;

    let daemon_connected = app.connection.connected;

    if app.chat_model().is_none() {
        app.mode = Mode::TaskList;
        return false;
    }

    if let Some(handled) = handle_statusbar_preferences_key(app, key) {
        return handled;
    }

    if let Some(handled) = handle_theme_picker_key(app, key) {
        return handled;
    }

    if handle_workspace_key(app, key) {
        return false;
    }

    if app.shell_input_active() {
        return app.handle_shell_key(key);
    }

    if is_control_c_key(key) {
        return false;
    }

    let input_width = app
        .chat_workspace()
        .map(|workspace| workspace.focused_tab_id())
        .and_then(|tab_id| app.render.chat_panes.get(&tab_id))
        .map_or(80, |render| render.input_width);
    let chat = app.chat_model_mut().unwrap();

    if chat.pending_confirmation.is_some() {
        return handle_confirmation_key(chat, key);
    }

    if should_open_shell_from_key(app, key) {
        app.open_shell_pane();
        return false;
    }

    if let Some(handled) = handle_session_picker_key(app, key) {
        return handled;
    }

    if let Some(handled) = handle_agent_picker_key(app, key) {
        return handled;
    }

    let chat = match app.chat_model_mut() {
        Some(c) => c,
        None => return false,
    };
    let is_slash = chat.input.starts_with('/');
    let is_mention = chat.mention_picker_active();

    // Detect paste: if Enter arrives within 50ms of the previous key event,
    // it's part of a paste — insert newline instead of sending.
    let now = Instant::now();
    let rapid_arrival = match chat.last_key_time {
        Some(t) => now.saturating_duration_since(t) < Duration::from_millis(50),
        None => false,
    };
    chat.last_key_time = Some(now);

    if key.code == KeyCode::Esc && chat.agent_busy && chat.is_interrupt_armed() {
        app.interrupt_focused_chat();
        return false;
    }

    match key.code {
        KeyCode::F(1) => {
            chat.show_help = !chat.show_help;
            chat.show_session_picker = false;
            chat.show_agent_picker = false;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            false
        }
        KeyCode::Esc if chat.show_help => {
            chat.show_help = false;
            false
        }
        KeyCode::Esc if is_mention => {
            chat.dismiss_mention_picker();
            false
        }
        KeyCode::Esc if is_slash && chat.input.len() > 1 => {
            chat.input.truncate(1);
            chat.cursor = chat.cursor.min(1);
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc if is_slash => {
            chat.clear_input();
            chat.reset_slash_selection();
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
            } else if is_mention {
                if !chat.complete_selected_mention() {
                    chat.dismiss_mention_picker();
                }
                chat.last_key_time = None;
                false
            } else if rapid_arrival {
                chat.insert_at_cursor('\n');
                if is_slash {
                    chat.reset_slash_selection();
                }
                false
            } else {
                // Extract input and clear chat, then drop borrow
                let (input_text, is_slash_cmd, mentions) = {
                    let input = chat.input.trim().to_string();
                    if input.is_empty() || (chat.agent_busy && !is_slash) {
                        return false;
                    }
                    let is_slash = input.starts_with('/');
                    if !is_slash && !daemon_connected {
                        chat.notify_warn(
                            "Daemon not connected. Start kxaid or reconnect; draft preserved.",
                        );
                        return false;
                    }
                    let mentions = chat.take_input_mentions();
                    chat.clear_input();
                    if is_slash {
                        chat.reset_slash_selection();
                    }
                    (input, is_slash, mentions)
                };
                // chat borrow is dropped — can re-borrow app
                if is_slash_cmd {
                    handle_slash_command(app, &input_text)
                } else {
                    let turn = app.prepare_chat_turn(input_text, &mentions);
                    app.send_prepared_chat_turn(turn);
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
        KeyCode::Up if is_mention => {
            chat.mention_selection_up();
            false
        }
        KeyCode::Up if is_slash => {
            chat.slash_selection_up(chat.slash_cmd_count());
            false
        }
        KeyCode::Up => {
            let prev = chat.cursor;
            chat.cursor_up(input_width);
            if chat.cursor == prev {
                if chat.cursor == 0 {
                    chat.history_up();
                } else {
                    chat.cursor = 0;
                }
            }
            false
        }
        KeyCode::Down if is_mention => {
            chat.mention_selection_down();
            false
        }
        KeyCode::Down if is_slash => {
            chat.slash_selection_down(chat.slash_cmd_count());
            false
        }
        KeyCode::Down => {
            let prev = chat.cursor;
            chat.cursor_down(input_width);
            if chat.cursor == prev {
                if chat.cursor == chat.input.len() {
                    chat.history_down();
                } else {
                    chat.cursor = chat.input.len();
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
        KeyCode::Tab if is_mention => {
            chat.complete_selected_mention();
            chat.last_key_time = None;
            false
        }
        KeyCode::Tab if is_slash => {
            let matching: Vec<_> = matching_slash_commands(&chat.input).collect();
            if let Some(cmd) =
                matching.get(chat.slash_selection.min(matching.len().saturating_sub(1)))
            {
                chat.complete_to_selected(cmd.name);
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
            let opened = chat.insert_at_cursor(c);
            if is_slash {
                chat.reset_slash_selection();
            }
            if opened {
                app.refresh_chat_mention_candidates();
            }
            false
        }
        _ => false,
    }
}

fn handle_statusbar_preferences_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::KeyCode;

    if !app.overlay.preferences_open {
        return None;
    }
    const PREFERENCE_ROWS: usize = 4;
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
            2 => {
                let mut candidate = app.render.preferences;
                candidate.fps = next_frame_rate(candidate.fps);
                save_render_candidate(app, candidate);
            }
            _ => {
                let mut candidate = app.render.preferences;
                candidate.synchronized_output = candidate.synchronized_output.next();
                save_render_candidate(app, candidate);
            }
        },
        _ => {}
    }
    Some(false)
}

fn next_frame_rate(current: u16) -> u16 {
    const FRAME_RATES: [u16; 7] = [10, 30, 60, 90, 120, 144, 240];
    FRAME_RATES
        .into_iter()
        .find(|candidate| *candidate > current)
        .unwrap_or(FRAME_RATES[0])
}

fn save_render_candidate(app: &mut App, candidate: RenderPreferences) {
    save_render_candidate_with(app, candidate, persist_render_preferences);
}

fn save_render_candidate_with(
    app: &mut App,
    candidate: RenderPreferences,
    persist: impl FnOnce(&RenderPreferences) -> Result<(), String>,
) {
    match persist(&candidate) {
        Ok(()) => app.apply_render_preferences(candidate),
        Err(error) => {
            if let Some(chat) = app.chat_model_mut() {
                chat.notify_error(format!("Failed to save preferences: {error}"));
            }
        }
    }
}

fn handle_workspace_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    if key.modifiers.contains(KeyModifiers::CONTROL) {
        match key.code {
            KeyCode::Char('n') | KeyCode::Char('N') => {
                app.create_blank_chat_tab();
                return true;
            }
            KeyCode::Char('w') | KeyCode::Char('W') => {
                app.close_focused_chat_tab();
                return true;
            }
            KeyCode::Char('h') | KeyCode::Char('H') => {
                app.focus_chat_pane_direction(SpatialDirection::Left);
                return true;
            }
            KeyCode::Char('j') | KeyCode::Char('J') => {
                app.focus_chat_pane_direction(SpatialDirection::Down);
                return true;
            }
            KeyCode::Char('k') | KeyCode::Char('K') => {
                app.focus_chat_pane_direction(SpatialDirection::Up);
                return true;
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                app.focus_chat_pane_direction(SpatialDirection::Right);
                return true;
            }
            _ => {}
        }
    }

    if key.modifiers.contains(KeyModifiers::ALT) {
        match key.code {
            KeyCode::Left => {
                app.focus_previous_chat_tab();
                return true;
            }
            KeyCode::Right => {
                app.focus_next_chat_tab();
                return true;
            }
            KeyCode::Char(c) if ('1'..='4').contains(&c) => {
                app.focus_chat_tab_index(c as usize - '1' as usize);
                return true;
            }
            _ => {}
        }
    }

    false
}

pub fn on_mouse(app: &mut App, ev: &crossterm::event::MouseEvent) {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};
    use ratatui::layout::Rect;

    if app.overlay.preferences_open {
        return;
    }

    let pos = ratatui::layout::Position::new(ev.column, ev.row);

    if matches!(ev.kind, MouseEventKind::Moved) {
        app.render.chat_workspace.hovered_tab = app.render.chat_workspace.tab_at(pos);
        return;
    }

    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left)) {
        let close_tab_id = app
            .chat_workspace()
            .and_then(|workspace| app.render.chat_workspace.close_tab_at(workspace, pos));
        if let Some(tab_id) = close_tab_id {
            app.focus_chat_tab(tab_id);
            app.close_focused_chat_tab();
            return;
        }

        let tab_id = app.render.chat_workspace.tab_at(pos);
        if let Some(tab_id) = tab_id {
            if ev.modifiers.contains(KeyModifiers::CONTROL) {
                app.split_chat_tab(tab_id);
            } else if app
                .chat_workspace()
                .is_some_and(|workspace| workspace.is_tab_visible(tab_id))
            {
                app.focus_chat_pane(tab_id);
            } else {
                app.focus_chat_tab(tab_id);
            }
            return;
        }
    }

    let pane_id = app.render.chat_workspace.pane_at(pos);

    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && let Some(tab_id) = pane_id
    {
        app.focus_chat_pane(tab_id);
    }

    let focused_tab_id = app
        .chat_workspace()
        .map(|workspace| workspace.focused_tab_id());
    let help_contains = focused_tab_id
        .and_then(|tab_id| app.render.chat_panes.get(&tab_id))
        .is_some_and(|render| render.help_area.contains(pos));
    if let Some(chat) = app.chat_model_mut()
        && matches!(ev.kind, MouseEventKind::Down(_))
        && chat.show_help
        && help_contains
    {
        chat.show_help = false;
        return;
    }

    let target_tab = match ev.kind {
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => pane_id,
        MouseEventKind::Down(_) | MouseEventKind::Drag(_) => app
            .render
            .chat_panes
            .iter()
            .find_map(|(tab_id, render)| render.scrollbar_area.contains(pos).then_some(*tab_id))
            .or(pane_id),
        _ => pane_id,
    };

    let Some(target_tab) = target_tab else {
        return;
    };
    let (detail_entry, scrollbar_area) = app
        .render
        .chat_panes
        .get(&target_tab)
        .map(|render| {
            (
                render
                    .detail_toggle_areas
                    .iter()
                    .find(|hit| hit.area.contains(pos))
                    .map(|hit| hit.entry_idx),
                render.scrollbar_area,
            )
        })
        .unwrap_or((None, Rect::default()));
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && let Some(entry_idx) = detail_entry
    {
        let toggled = app
            .chat_workspace_mut()
            .and_then(|workspace| workspace.tab_mut(target_tab))
            .is_some_and(|tab| tab.chat.toggle_details(entry_idx));
        if toggled {
            app.render
                .chat_panes
                .entry(target_tab)
                .or_default()
                .pending_detail_viewport_adjustment = Some(entry_idx);
        }
        return;
    }

    let Some(chat) = app
        .chat_workspace_mut()
        .and_then(|workspace| workspace.tab_mut(target_tab))
        .map(|tab| &mut tab.chat)
    else {
        return;
    };

    if matches!(ev.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_))
        && scrollbar_area.contains(pos)
        && chat.max_scroll > 0
    {
        let row = ev.row.saturating_sub(scrollbar_area.y) as usize;
        let track_h = scrollbar_area.height as usize;
        let track_end = track_h.saturating_sub(1);
        let new_scroll = if track_end == 0 {
            Some(chat.max_scroll)
        } else {
            row.min(track_end)
                .saturating_mul(chat.max_scroll)
                .checked_div(track_end)
        };
        if let Some(new_scroll) = new_scroll {
            chat.scroll = new_scroll.min(chat.max_scroll);
            chat.auto_scroll = chat.scroll >= chat.max_scroll;
        }
        return;
    }

    match ev.kind {
        MouseEventKind::ScrollUp => chat.scroll_up(),
        MouseEventKind::ScrollDown => chat.scroll_down(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{pending_confirmation_for_test, test_app, test_root};
    use super::*;

    use kxai_core::chat::ConfirmationAction;

    #[test]
    fn statusbar_menu_toggles_optional_metrics() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("statusbar-menu");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/statusbar"));
        assert!(app.overlay.preferences_open);
        assert!(!app.overlay.show_cache);
        assert!(!app.overlay.show_spend);

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        ));
        assert!(app.overlay.show_cache);

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
        ));
        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)
        ));
        assert!(app.overlay.show_spend);

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        assert!(!app.overlay.preferences_open);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn render_preferences_apply_only_after_successful_persistence() {
        use crate::app::SynchronizedOutputMode;

        let root = test_root("render-preferences-save");
        let mut app = test_app(&root);
        let original = app.render.preferences;
        let candidate = RenderPreferences {
            fps: 144,
            synchronized_output: SynchronizedOutputMode::On,
        };

        save_render_candidate_with(&mut app, candidate, |_| Err("disk full".into()));
        assert_eq!(app.render.preferences, original);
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
        save_render_candidate_with(&mut app, candidate, |_| Ok(()));
        assert_eq!(app.render.preferences, candidate);
        assert_eq!(
            app.render.preferences_generation,
            generation.wrapping_add(1)
        );
        assert_eq!(next_frame_rate(73), 90);
        assert_eq!(next_frame_rate(240), 10);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn offline_enter_preserves_the_draft() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("offline-draft");
        let mut app = test_app(&root);
        app.connection.connected = false;
        app.chat_model_mut().unwrap().input = "keep this question".into();
        app.chat_model_mut().unwrap().cursor = "keep this question".len();

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        ));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.input, "keep this question");
        assert!(chat.messages.is_empty());
        assert!(
            chat.notifications
                .last()
                .unwrap()
                .text
                .contains("draft preserved")
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn arrow_keys_browse_input_history_without_scrolling_transcript() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("input-history-arrows");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.send("previous prompt".into());
            chat.scroll = 8;
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)
        ));
        {
            let chat = app.chat_model().unwrap();
            assert_eq!(chat.input, "previous prompt");
            assert_eq!(chat.scroll, 8);
            assert_eq!(chat.history_index, Some(0));
        }

        app.chat_model_mut().unwrap().cursor = "previous prompt".len();
        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
        ));
        {
            let chat = app.chat_model().unwrap();
            assert!(chat.input.is_empty());
            assert_eq!(chat.scroll, 8);
            assert_eq!(chat.history_index, None);
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)
        ));
        assert_eq!(app.chat_model().unwrap().scroll, 6);
        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)
        ));
        assert_eq!(app.chat_model().unwrap().scroll, 8);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn first_message_creates_session_immediately() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("session-on-first-send");
        let mut app = test_app(&root);
        app.connection.connected = true;
        {
            let chat = app.chat_model_mut().unwrap();
            chat.input = "first question".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        ));

        let tab = app.chat_workspace().unwrap().focused_tab().unwrap();
        let session_id = tab
            .session_id
            .expect("accepted first message should create a session");
        assert_eq!(app.session.store.current_id, Some(session_id));
        assert_eq!(app.session.store.sessions.len(), 1);
        assert_eq!(app.session.store.sessions[0].id, session_id);
        assert_eq!(app.session.store.sessions[0].message_count, 0);
        assert_eq!(tab.chat.pending_model_messages().len(), 1);
        assert!(!tab.chat.agent_busy);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sync_chat_session_persists_inactive_live_tabs() {
        use kxai_core::tool::ChatMessage;

        let root = test_root("sync-inactive-tabs");
        let mut app = test_app(&root);
        let first_id = app.chat_workspace().unwrap().focused_tab_id();
        let second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        let second_id = app.chat_workspace_mut().unwrap().add_tab(None, second_chat);
        app.focus_chat_tab(first_id);
        {
            let workspace = app.chat_workspace_mut().unwrap();
            workspace
                .tab_mut(first_id)
                .unwrap()
                .chat
                .messages
                .push(ChatMessage::user("first tab"));
            workspace
                .tab_mut(second_id)
                .unwrap()
                .chat
                .messages
                .push(ChatMessage::user("second tab"));
        }

        app.sync_chat_session();

        let workspace = app.chat_workspace().unwrap();
        let first_session = workspace.tab(first_id).unwrap().session_id.unwrap();
        let second_session = workspace.tab(second_id).unwrap().session_id.unwrap();
        assert_ne!(first_session, second_session);
        assert_eq!(
            app.session.store.load_messages(first_session)[0]
                .message
                .content,
            "first tab"
        );
        assert_eq!(
            app.session.store.load_messages(second_session)[0]
                .message
                .content,
            "second tab"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn queued_first_prompt_creates_a_titled_session_before_turn_execution() {
        let root = test_root("immediate-first-title");
        let mut app = test_app(&root);
        app.chat_model_mut()
            .unwrap()
            .send("  First\n queued\tprompt  ".into());

        app.sync_chat_session();

        let session_id = app.session.store.current_id.unwrap();
        assert_eq!(
            app.session.store.current_info().unwrap().title,
            "First queued prompt"
        );
        assert!(app.session.store.load_messages(session_id).is_empty());
        assert!(!app.chat_model().unwrap().agent_busy);
        let observer = crate::session::SessionStore::new(&root);
        assert_eq!(observer.sessions[0].title, "First queued prompt");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn queued_prompt_titles_a_legacy_empty_saved_session_immediately() {
        let root = test_root("legacy-empty-first-title");
        let mut app = test_app(&root);
        let session_id = app.session.store.create_session("Ask", "unit-model");
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(session_id);
            tab.chat.bind_conversation(Some(session_id));
            tab.chat.send("Legacy session request".into());
        }

        app.sync_chat_session();

        assert_eq!(
            app.session.store.current_info().unwrap().title,
            "Legacy session request"
        );
        assert!(app.session.store.load_messages(session_id).is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn closing_last_tab_resets_to_blank_session() {
        use kxai_core::tool::ChatMessage;

        let root = test_root("close-last-tab-reset");
        let mut app = test_app(&root);
        app.chat_model_mut()
            .unwrap()
            .messages
            .push(ChatMessage::user("draft session"));

        app.close_focused_chat_tab();

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.tab_count(), 1);
        assert_eq!(app.session.store.current_id, None);
        let chat = app.chat_model().unwrap();
        assert!(chat.messages.is_empty());
        assert!(chat.entries.is_empty());
        assert!(chat.pending_session_messages().is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ctrl_w_closes_the_focused_group_tab_and_dissolves_a_pair() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::layout::Rect;

        let root = test_root("ctrl-w-group-member");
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

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL)
        ));

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.tab_count(), 1);
        assert_eq!(workspace.focused_tab_id(), first);
        assert_eq!(workspace.visible_pane_count(), 1);
        assert!(workspace.split_tab_groups().is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mouse_tab_click_focuses_and_ctrl_click_splits() {
        use crate::app::HitArea;
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;

        let root = test_root("mouse-tab-focus-split");
        let mut app = test_app(&root);
        let first_id = app.chat_workspace().unwrap().focused_tab_id();
        app.chat_model_mut().unwrap().send("first message".into());
        let second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        let second_id = app.chat_workspace_mut().unwrap().add_tab(None, second_chat);
        app.render.chat_workspace.tab_hit_areas = vec![
            HitArea {
                id: first_id,
                area: Rect::new(0, 0, 8, 1),
            },
            HitArea {
                id: second_id,
                area: Rect::new(8, 0, 8, 1),
            },
        ];

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 9,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(app.chat_workspace().unwrap().focused_tab_id(), second_id);
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 1);

        app.focus_chat_tab(first_id);
        app.render.chat_workspace.tab_hit_areas = vec![HitArea {
            id: second_id,
            area: Rect::new(8, 0, 8, 1),
        }];
        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 9,
                row: 0,
                modifiers: KeyModifiers::CONTROL,
            },
        );
        assert_eq!(
            app.chat_workspace().unwrap().focused_pane_tab_id(),
            second_id
        );
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 2);

        app.render.chat_workspace.tab_hit_areas = vec![HitArea {
            id: first_id,
            area: Rect::new(0, 0, 8, 1),
        }];
        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 1,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(app.chat_workspace().unwrap().focused_tab_id(), first_id);
        assert_eq!(
            app.chat_workspace().unwrap().focused_pane_tab_id(),
            first_id
        );
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 2);

        let third_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("third tab");
        let third_id = app.chat_workspace_mut().unwrap().add_tab(None, third_chat);
        app.render.chat_workspace.tab_hit_areas = vec![HitArea {
            id: third_id,
            area: Rect::new(16, 0, 8, 1),
        }];
        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 17,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(app.chat_workspace().unwrap().focused_tab_id(), third_id);
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 1);
        assert_eq!(
            app.chat_workspace().unwrap().split_tab_groups(),
            vec![vec![first_id, second_id]]
        );

        app.render.chat_workspace.tab_hit_areas = vec![HitArea {
            id: first_id,
            area: Rect::new(0, 0, 8, 1),
        }];
        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 1,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(
            app.chat_workspace().unwrap().focused_pane_tab_id(),
            first_id
        );
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 2);

        app.render.chat_workspace.tab_hit_areas = vec![HitArea {
            id: third_id,
            area: Rect::new(16, 0, 8, 1),
        }];
        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 17,
                row: 0,
                modifiers: KeyModifiers::CONTROL,
            },
        );
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 3);
        assert_eq!(
            app.chat_workspace().unwrap().split_tab_groups(),
            vec![vec![first_id, second_id, third_id]]
        );
        assert_eq!(app.chat_workspace().unwrap().focused_tab_id(), third_id);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mouse_saved_tab_focus_and_hover_close() {
        use crate::app::HitArea;
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;

        let root = test_root("mouse-ctrl-click-blank-full");
        let mut app = test_app(&root);
        let session_id = app.session.store.create_session("Ask", "saved-model");
        let saved_tab_id = app.chat_workspace().unwrap().focused_tab_id();
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(session_id);
            tab.shell_session_id = Some(session_id);
            tab.chat.send("saved pane".into());
        }
        let blank_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("blank tab");
        let blank_tab_id = app
            .chat_workspace_mut()
            .unwrap()
            .add_and_focus_tab(None, blank_chat);
        assert_eq!(app.chat_workspace().unwrap().focused_tab_id(), blank_tab_id);
        app.render.chat_workspace.tab_hit_areas = vec![HitArea {
            id: saved_tab_id,
            area: Rect::new(0, 0, 8, 1),
        }];
        app.render.chat_workspace.tab_close_hit_areas = vec![HitArea {
            id: saved_tab_id,
            area: Rect::new(7, 0, 1, 1),
        }];

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 1,
                row: 0,
                modifiers: KeyModifiers::CONTROL,
            },
        );

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.focused_tab_id(), saved_tab_id);
        assert_eq!(workspace.visible_pane_count(), 1);
        assert_eq!(app.session.store.current_id, Some(session_id));

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Moved,
                column: 7,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
        );
        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 7,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert!(app.chat_workspace().unwrap().tab(saved_tab_id).is_none());
        assert_eq!(app.chat_workspace().unwrap().focused_tab_id(), blank_tab_id);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn wheel_over_transcript_and_input_scrolls_without_browsing_history() {
        use crate::app::HitArea;
        use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;

        let root = test_root("mouse-wheel-chat-rows");
        let mut app = test_app(&root);
        let tab_id = app.chat_workspace().unwrap().focused_tab_id();
        app.render.chat_workspace.pane_hit_areas = vec![HitArea {
            id: tab_id,
            area: Rect::new(0, 1, 80, 20),
        }];
        {
            let workspace = app.chat_workspace_mut().unwrap();
            let chat = &mut workspace.tab_mut(tab_id).unwrap().chat;
            chat.send("previous prompt".into());
            chat.history_up();
            chat.scroll = 10;
            chat.max_scroll = 20;
        }

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 20,
                row: 5,
                modifiers: KeyModifiers::NONE,
            },
        );
        {
            let chat = app.chat_model().unwrap();
            assert_eq!(chat.scroll, 8);
            assert_eq!(chat.input, "previous prompt");
            assert_eq!(chat.history_index, Some(0));
        }

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 20,
                row: 19,
                modifiers: KeyModifiers::NONE,
            },
        );
        {
            let chat = app.chat_model().unwrap();
            assert_eq!(chat.scroll, 10);
            assert_eq!(chat.input, "previous prompt");
            assert_eq!(chat.history_index, Some(0));
        }

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn wheel_in_split_pane_routes_both_chat_rows_without_touching_input_history() {
        use crate::app::HitArea;
        use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;

        let root = test_root("mouse-wheel-split-chat-rows");
        let mut app = test_app(&root);
        let first_id = app.chat_workspace().unwrap().focused_tab_id();
        let second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        let second_id = app.chat_workspace_mut().unwrap().add_tab(None, second_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(second_id, Rect::new(0, 1, 80, 20))
        );
        app.focus_chat_pane(first_id);

        app.render.chat_workspace.pane_hit_areas = vec![
            HitArea {
                id: first_id,
                area: Rect::new(0, 1, 40, 20),
            },
            HitArea {
                id: second_id,
                area: Rect::new(40, 1, 40, 20),
            },
        ];
        {
            let workspace = app.chat_workspace_mut().unwrap();
            workspace.tab_mut(first_id).unwrap().chat.scroll = 6;
            let second = &mut workspace.tab_mut(second_id).unwrap().chat;
            second.send("second pane prompt".into());
            second.history_up();
            second.scroll = 10;
            second.max_scroll = 20;
        }

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 50,
                row: 5,
                modifiers: KeyModifiers::NONE,
            },
        );
        {
            let workspace = app.chat_workspace().unwrap();
            let first = workspace.tab(first_id).unwrap();
            let second = workspace.tab(second_id).unwrap();
            assert_eq!(first.chat.scroll, 6);
            assert_eq!(second.chat.scroll, 8);
            assert_eq!(second.chat.input, "second pane prompt");
            assert_eq!(second.chat.history_index, Some(0));
            assert_eq!(workspace.focused_pane_tab_id(), first_id);
        }

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 50,
                row: 19,
                modifiers: KeyModifiers::NONE,
            },
        );

        let workspace = app.chat_workspace().unwrap();
        let first = workspace.tab(first_id).unwrap();
        let second = workspace.tab(second_id).unwrap();
        assert_eq!(first.chat.scroll, 6);
        assert_eq!(second.chat.scroll, 10);
        assert_eq!(second.chat.input, "second pane prompt");
        assert_eq!(second.chat.history_index, Some(0));
        assert_eq!(workspace.focused_pane_tab_id(), first_id);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mouse_pane_focus_and_scrollbar_route_to_target_pane() {
        use crate::app::{DetailToggleHitArea, HitArea};
        use crate::model::chat::{ChatEntry, ChatEntryKind};
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;

        let root = test_root("mouse-pane-scrollbar");
        let mut app = test_app(&root);
        let first_id = app.chat_workspace().unwrap().focused_tab_id();
        let second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        let second_id = app.chat_workspace_mut().unwrap().add_tab(None, second_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(second_id, Rect::new(0, 1, 80, 20))
        );
        app.focus_chat_pane(first_id);
        app.render.chat_workspace.pane_hit_areas = vec![
            HitArea {
                id: first_id,
                area: Rect::new(0, 1, 40, 20),
            },
            HitArea {
                id: second_id,
                area: Rect::new(40, 1, 40, 20),
            },
        ];
        {
            let second = app
                .chat_workspace_mut()
                .unwrap()
                .tab_mut(second_id)
                .unwrap();
            second.chat.max_scroll = 100;
        }
        app.render
            .chat_panes
            .entry(second_id)
            .or_default()
            .scrollbar_area = Rect::new(79, 1, 1, 20);

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 45,
                row: 3,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(
            app.chat_workspace().unwrap().focused_pane_tab_id(),
            second_id
        );

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 79,
                row: 11,
                modifiers: KeyModifiers::NONE,
            },
        );
        let second = app.chat_workspace().unwrap().tab(second_id).unwrap();
        assert_eq!(second.chat.scroll, 52);
        assert!(!second.chat.auto_scroll);

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 79,
                row: 20,
                modifiers: KeyModifiers::NONE,
            },
        );
        let second = app.chat_workspace().unwrap().tab(second_id).unwrap();
        assert_eq!(second.chat.scroll, 100);
        assert!(second.chat.auto_scroll);

        {
            let second = app
                .chat_workspace_mut()
                .unwrap()
                .tab_mut(second_id)
                .unwrap();
            second.chat.entries.push(ChatEntry {
                kind: ChatEntryKind::Thought {
                    duration: None,
                    expanded: false,
                },
                text: "checking the repository".into(),
                action: None,
            });
        }
        app.render
            .chat_panes
            .entry(second_id)
            .or_default()
            .detail_toggle_areas = vec![DetailToggleHitArea {
            entry_idx: 0,
            area: Rect::new(45, 5, 20, 1),
        }];
        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 50,
                row: 5,
                modifiers: KeyModifiers::NONE,
            },
        );
        let second = app.chat_workspace().unwrap().tab(second_id).unwrap();
        assert!(matches!(
            second.chat.entries[0].kind,
            ChatEntryKind::Thought { expanded: true, .. }
        ));
        assert_eq!(
            app.render
                .chat_panes
                .get(&second_id)
                .and_then(|render| render.pending_detail_viewport_adjustment),
            Some(0)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn confirmation_consumes_navigation_before_picker_and_slash_state() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("confirm-priority");
        let mut app = test_app(&root);
        let mut response_rx = pending_confirmation_for_test(&mut app);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.show_session_picker = true;
            chat.session_picker_selection = 0;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
            chat.slash_selection = 0;
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
        ));
        {
            let chat = app.chat_model().unwrap();
            assert_eq!(chat.pending_confirmation.as_ref().unwrap().selection, 1);
            assert_eq!(chat.session_picker_selection, 0);
            assert_eq!(chat.slash_selection, 0);
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));
        assert_eq!(
            app.chat_model()
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .selection,
            2
        );

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        assert!(app.chat_model().unwrap().pending_confirmation.is_none());
        assert!(app.chat_model().unwrap().show_session_picker);
        assert!(matches!(
            response_rx.try_recv(),
            Ok(ConfirmationAction::Deny)
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn shell_input_pauses_while_confirmation_is_pending_and_resumes_afterward() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("shell-confirm-priority");
        let mut app = test_app(&root);
        app.open_shell_pane();
        assert!(app.shell_pane_visible());
        assert!(app.shell_input_active());

        let mut response_rx = pending_confirmation_for_test(&mut app);
        assert!(!app.shell_input_active());

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        ));
        assert!(app.shell_pane_visible());
        assert!(app.chat_model().unwrap().pending_confirmation.is_some());

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        assert!(matches!(
            response_rx.try_recv(),
            Ok(ConfirmationAction::Deny)
        ));
        assert!(app.shell_input_active());

        app.send_shell_paste("exit\n");
        app.hide_shell_pane();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opening_shell_on_blank_chat_does_not_create_session() {
        let root = test_root("shell-no-placeholder");
        let mut app = test_app(&root);

        app.open_shell_pane();

        assert_eq!(app.session.store.current_id, None);
        assert!(app.session.store.sessions.is_empty());
        assert!(app.shell.active_session.is_some());
        assert_eq!(app.shell.sessions.len(), 1);

        app.send_shell_paste("exit\n");
        app.hide_shell_pane();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn first_message_after_transient_shell_rebinds_shell_to_saved_session() {
        let root = test_root("shell-rebind");
        let mut app = test_app(&root);

        app.open_shell_pane();
        let transient_id = app.shell.active_session.expect("shell opens");

        app.chat_model_mut()
            .unwrap()
            .messages
            .push(kxai_core::tool::ChatMessage::user("first saved message"));
        app.sync_chat_session();

        let session_id = app
            .session
            .store
            .current_id
            .expect("first message creates session");
        assert_ne!(session_id, transient_id);
        assert_eq!(app.shell.active_session, Some(session_id));
        assert!(app.shell.sessions.contains_key(&session_id));
        assert!(!app.shell.sessions.contains_key(&transient_id));
        assert_eq!(app.session.store.sessions.len(), 1);

        app.send_shell_paste("exit\n");
        app.hide_shell_pane();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn token_only_dirty_state_does_not_create_session() {
        let root = test_root("token-only-no-placeholder");
        let mut app = test_app(&root);

        app.chat_model_mut().unwrap().token_usage = 42;
        app.sync_chat_session();

        assert_eq!(app.session.store.current_id, None);
        assert!(app.session.store.sessions.is_empty());
        assert!(!app.chat_model().unwrap().session_token_needs_sync());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn chat_ctrl_c_is_consumed_without_quitting_or_editing_input() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("ctrl-c-noop");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.input = "draft".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ));

        let chat = app.chat_model().unwrap();
        assert!(matches!(app.mode, Mode::Chat));
        assert_eq!(chat.input, "draft");
        assert_eq!(chat.cursor, "draft".len());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_slash_command_without_rotating_agent() {
        use crate::model::chat::AgentType;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.current_agent = AgentType::Ask;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.input, "/agent");
        assert_eq!(chat.cursor, "/agent".len());
        assert_eq!(chat.current_agent, AgentType::Ask);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_or_enter_completes_a_mention_and_the_next_enter_sends() {
        use crate::model::chat::{MentionCandidate, MentionKind};
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        for (completion_key, label) in [(KeyCode::Tab, "tab"), (KeyCode::Enter, "enter")] {
            let root = test_root(&format!("mention-{label}"));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("note file.txt"), "context").unwrap();
            let mut app = test_app(&root);
            app.session.current_dir = root.to_string_lossy().to_string();
            app.connection.connected = true;
            {
                let chat = app.chat_model_mut().unwrap();
                chat.insert_at_cursor('@');
                chat.set_mention_candidates(vec![MentionCandidate {
                    kind: MentionKind::File,
                    target: "note file.txt".into(),
                    description: "file".into(),
                }]);
            }

            assert!(!on_key(
                &mut app,
                &KeyEvent::new(completion_key, KeyModifiers::NONE)
            ));
            assert_eq!(app.chat_model().unwrap().input, "@note file.txt ");

            assert!(!on_key(
                &mut app,
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
            ));
            let session_id = app.session.store.current_id.unwrap().to_string();
            let chat = app.chat_model().unwrap();
            assert!(chat.input.is_empty());
            assert!(chat.messages.is_empty());
            let pending = chat.pending_model_messages();
            assert_eq!(pending.len(), 2);
            assert!(pending[0].is_direct_user_request());
            assert_eq!(
                pending[1].source.as_deref(),
                Some("repository_file:note file.txt")
            );
            assert_eq!(chat.bound_conversation_id(), Some(session_id.as_str()));
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn typing_at_loads_mentions_from_the_chat_working_directory() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("mention-discovery");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("found.rs"), "context").unwrap();
        let mut app = test_app(&root);
        app.session.current_dir = root.to_string_lossy().into_owned();

        on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('@'), KeyModifiers::SHIFT),
        );

        let chat = app.chat_model().unwrap();
        assert!(chat.mention_picker_active());
        assert_eq!(chat.mention_candidate_at(0).unwrap().target, "found.rs");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_slash_command_with_space_prefix() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab-space");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.input = "/tab ".into();
            chat.cursor = chat.input.len();
            assert_eq!(chat.slash_cmd_count(), 1);
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.input, "/tab close");
        assert_eq!(chat.cursor, "/tab close".len());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_slash_command_no_match_leaves_input() {
        use crate::model::chat::AgentType;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab-no-match");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.current_agent = AgentType::Ask;
            chat.input = "/wat".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.input, "/wat");
        assert_eq!(chat.cursor, "/wat".len());
        assert_eq!(chat.current_agent, AgentType::Ask);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_slash_command_while_agent_busy() {
        use crate::model::chat::AgentType;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-tab-busy");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.agent_busy = true;
            chat.current_agent = AgentType::Ask;
            chat.input = "/ag".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
        ));

        let chat = app.chat_model().unwrap();
        assert!(chat.agent_busy);
        assert_eq!(chat.input, "/agent");
        assert_eq!(chat.cursor, "/agent".len());
        assert_eq!(chat.current_agent, AgentType::Ask);

        let _ = std::fs::remove_dir_all(root);
    }
}
