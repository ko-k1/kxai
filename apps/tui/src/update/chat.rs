mod agent_picker;
mod bash_input;
mod confirmation;
mod login;
mod model_picker;
mod readline;
mod regions;
mod search;
mod selection;
mod session_picker;
mod shell_trigger;
mod sidebar;
mod slash;
#[cfg(test)]
mod test_support;
mod transcript_mode;

use std::time::{Duration, Instant};

use crate::app::{App, TuiPreferences, persist_tui_preferences};

/// Rows PgUp and PgDn move the help pane.
const HELP_PAGE: usize = 10;
/// A bound past any help's length; the view clamps to the real end.
const MAX_HELP_SCROLL: usize = 1_000;
use crate::model::Mode;
use crate::model::chat::{SpatialDirection, matching_slash_commands, slash_command_to_run};

use agent_picker::{handle_agent_picker_key, normal_chat_tab_agent};
use confirmation::handle_confirmation_key;
use login::handle_login_key;
use model_picker::handle_model_picker_key;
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
    let copied = app.poll_copy_reports();
    app.poll_chat_compactions();
    app.poll_chat_undos();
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
    theme_changed || copied || notifications_before != notifications_after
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

    // WHY before the workspace keys: Ctrl+N moves an open list's highlight
    // before it can open a new tab.
    if readline::handle_list_navigation_key(app, key) {
        return false;
    }

    if handle_workspace_key(app, key) {
        return false;
    }

    if app.shell_input_active() {
        return app.handle_shell_key(key);
    }

    if app.sidebar_input_active() {
        return sidebar::on_key(app, key);
    }

    if let Some(handled) = search::on_key(app, key) {
        return handled;
    }

    if let Some(handled) = transcript_mode::on_key(app, key) {
        return handled;
    }

    if let Some(handled) = selection::on_key(app, key) {
        return handled;
    }

    // A running interactive `bash` call owns the composer until its line is
    // sent or the user detaches with Ctrl+X. WHY `false`: this function
    // returns "quit the app", not "key consumed"; a consumed key must not
    // exit the TUI.
    if bash_input::on_key(app, key) {
        return false;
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

    if chat.show_about {
        // The About pane is modal: it closes on Esc, Enter, or q, gives way
        // to Help on F1, and swallows everything else.
        match key.code {
            KeyCode::F(1) => {
                chat.show_about = false;
                chat.show_help = true;
            }
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => chat.show_about = false,
            _ => {}
        }
        return false;
    }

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

    if let Some(handled) = handle_model_picker_key(app, key) {
        return handled;
    }

    if let Some(handled) = handle_login_key(app, key) {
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

    // WHY before Esc and the edit keys: an open search owns typing and Esc.
    if readline::handle_history_search_key(chat, key) {
        return false;
    }
    match readline::handle_readline_key(chat, key) {
        readline::Edited::No => {}
        readline::Edited::Yes => return false,
        readline::Edited::OpenedMentions => {
            app.refresh_chat_mention_candidates();
            return false;
        }
    }

    if key.code == KeyCode::Esc && chat.agent_busy && chat.is_interrupt_armed() {
        app.interrupt_focused_chat();
        return false;
    }

    match key.code {
        KeyCode::F(1) => {
            chat.show_help = !chat.show_help;
            chat.help_scroll = 0;
            chat.show_session_picker = false;
            chat.show_agent_picker = false;
            chat.model_picker = None;
            chat.login_pane = None;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            false
        }
        KeyCode::Esc if chat.show_help => {
            chat.show_help = false;
            false
        }
        // WHY here: an open help pane owns scrolling; the view clamps the
        // row, so these only need a bound against overflow.
        KeyCode::Up if chat.show_help => {
            chat.help_scroll = chat.help_scroll.saturating_sub(1);
            false
        }
        KeyCode::Down if chat.show_help => {
            chat.help_scroll = (chat.help_scroll + 1).min(MAX_HELP_SCROLL);
            false
        }
        KeyCode::PageUp if chat.show_help => {
            chat.help_scroll = chat.help_scroll.saturating_sub(HELP_PAGE);
            false
        }
        KeyCode::PageDown if chat.show_help => {
            chat.help_scroll = (chat.help_scroll + HELP_PAGE).min(MAX_HELP_SCROLL);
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
        // WHY: chat is the start page; bare Esc stays in chat (it only
        // dismisses overlays above). Use /tasks or /graph to visit menus.
        KeyCode::Esc => false,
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
                            "Not connected to the daemon; reconnect to send (draft kept).",
                        );
                        return false;
                    }
                    let input = if is_slash {
                        slash_command_to_run(&input, chat.slash_selection)
                    } else {
                        input
                    };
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
            chat.page_up();
            false
        }
        KeyCode::PageDown => {
            chat.page_down();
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
                chat.complete_to_selected(&cmd.completion());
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
            KeyCode::Char('g') | KeyCode::Char('G') => {
                crate::update::graph::open_session_graph(app);
                return true;
            }
            // WHY not in the terminal: readline uses Ctrl+B there.
            KeyCode::Char('b') | KeyCode::Char('B') if !app.shell_input_active() => {
                app.toggle_sidebar();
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

    // WHY before the Alt bindings: Alt+Left/Right switch tabs whatever else
    // is held, so the resize chords must be claimed first.
    if key
        .modifiers
        .contains(KeyModifiers::ALT | KeyModifiers::SHIFT)
    {
        match key.code {
            KeyCode::Up if app.shell_pane_visible() => {
                app.grow_terminal_pane(1);
                return true;
            }
            KeyCode::Down if app.shell_pane_visible() => {
                app.grow_terminal_pane(-1);
                return true;
            }
            // The separator sits left of the sidebar: Left widens it.
            KeyCode::Left if app.sidebar_visible() => {
                app.grow_sidebar_pane(1);
                return true;
            }
            KeyCode::Right if app.sidebar_visible() => {
                app.grow_sidebar_pane(-1);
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

/// Everything a resting pointer changes on the chat screen, read from the
/// last frame's geometry: the hovered tab (and its close button), the
/// hovered or held region separator, and per pane the hovered toggle row,
/// pinned prompt, version label, and copy button.
///
/// WHY: terminals report every pointer move once mouse capture is on, and
/// each report drew a whole frame. A move that leaves these unchanged draws
/// nothing new, so it needs no frame. Add a field here with any new hover
/// look, or it will lag one frame behind the pointer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HoverTargets {
    tab: Option<crate::model::chat::ChatTabId>,
    separator: Option<crate::model::chat::RegionSeparator>,
    dragging: Option<crate::model::chat::RegionSeparator>,
    panes: Vec<(crate::model::chat::ChatTabId, PaneHover)>,
}

#[derive(Debug, PartialEq, Eq)]
struct PaneHover {
    toggle: Option<ratatui::layout::Rect>,
    sticky: bool,
    version: bool,
    copy: Option<(usize, u16)>,
}

pub(crate) fn hover_targets(app: &App) -> HoverTargets {
    let workspace = &app.render.chat_workspace;
    let mut panes: Vec<(crate::model::chat::ChatTabId, PaneHover)> = app
        .render
        .chat_panes
        .iter()
        .map(|(tab_id, pane)| {
            let at = |area: Option<ratatui::layout::Rect>| {
                pane.hovered_position
                    .zip(area)
                    .is_some_and(|(position, area)| area.contains(position))
            };
            let hover = PaneHover {
                toggle: pane.hovered_position.and_then(|position| {
                    pane.detail_toggle_areas
                        .iter()
                        .find(|hit| hit.area.contains(position))
                        .map(|hit| hit.area)
                }),
                sticky: at(pane.sticky_user_msg_area),
                version: at(pane.version_area),
                copy: pane
                    .hovered_position
                    .and_then(|position| crate::view::chat::copy_button_hit(pane, position)),
            };
            (*tab_id, hover)
        })
        .collect();
    panes.sort_by_key(|(tab_id, _)| *tab_id);
    HoverTargets {
        tab: workspace.hovered_tab,
        separator: workspace.hovered_separator,
        dragging: workspace.dragging_separator,
        panes,
    }
}

pub fn on_mouse(app: &mut App, ev: &crossterm::event::MouseEvent) {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};
    use ratatui::layout::Rect;

    if app.overlay.preferences_open {
        return;
    }

    let pos = ratatui::layout::Position::new(ev.column, ev.row);

    // A held selection follows the pointer anywhere, even off its pane.
    if matches!(
        ev.kind,
        MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
    ) && let Some(tab_id) = selection::dragging_tab(app)
    {
        selection::on_drag_or_release(app, tab_id, ev);
        return;
    }

    // A scrollbar drag keeps hold of its pane until release, so the pointer
    // may leave the one-column track sideways.
    let scrollbar_drag = app
        .render
        .chat_panes
        .iter()
        .find_map(|(tab_id, render)| render.scrollbar_dragging.then_some(*tab_id));
    if matches!(ev.kind, MouseEventKind::Down(_))
        || matches!(ev.kind, MouseEventKind::Up(MouseButton::Left))
    {
        for render in app.render.chat_panes.values_mut() {
            render.scrollbar_dragging = false;
        }
    }
    if let Some(tab_id) = scrollbar_drag {
        match ev.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                scroll_to_scrollbar_row(app, tab_id, ev.row);
                return;
            }
            MouseEventKind::Up(MouseButton::Left) => return,
            _ => {}
        }
    }

    if regions::on_mouse(app, ev) {
        return;
    }

    if matches!(ev.kind, MouseEventKind::Moved) {
        app.render.chat_workspace.hovered_tab = app.render.chat_workspace.tab_at(pos);
        for render in app.render.chat_panes.values_mut() {
            render.hovered_position = Some(pos);
        }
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

    // Any click closes the About pane, like the help hint says.
    if let Some(chat) = app.chat_model_mut()
        && matches!(ev.kind, MouseEventKind::Down(_))
        && chat.show_about
    {
        chat.show_about = false;
        return;
    }

    let on_version = focused_tab_id
        .and_then(|tab_id| app.render.chat_panes.get(&tab_id))
        .and_then(|render| render.version_area)
        .is_some_and(|area| area.contains(pos));
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && on_version
        && let Some(chat) = app.chat_model_mut()
    {
        chat.show_about = true;
        chat.show_help = false;
        chat.show_session_picker = false;
        chat.show_agent_picker = false;
        chat.model_picker = None;
        chat.login_pane = None;
        chat.show_theme_picker = false;
        chat.theme_picker_items.clear();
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

    // WHY: Clicking the sticky user-message header scrolls back to the prompt
    // so the full message (and the assistant reply below it) is in view.
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left)) {
        let sticky_target = app.render.chat_panes.get(&target_tab).and_then(|r| {
            match (r.sticky_user_msg_area, r.sticky_user_msg_scroll_target) {
                (Some(area), Some(target)) if area.contains(pos) => Some(target),
                _ => None,
            }
        });
        if let Some(scroll_target) = sticky_target {
            if let Some(chat) = app
                .chat_workspace_mut()
                .and_then(|workspace| workspace.tab_mut(target_tab))
                .map(|tab| &mut tab.chat)
            {
                chat.scroll = scroll_target;
                chat.auto_scroll = false;
            }
            return;
        }
    }

    // A code block's copy button answers a click in every mouse mode that
    // takes clicks.
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && selection::on_copy_button(app, target_tab, ev)
    {
        return;
    }

    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && app.render.mouse.mode == crate::app::MouseMode::Full
        && !scrollbar_area.contains(pos)
        && selection::on_press(app, target_tab, ev)
    {
        return;
    }

    if matches!(ev.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_))
        && scrollbar_area.contains(pos)
        && scroll_to_scrollbar_row(app, target_tab, ev.row)
    {
        if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some(render) = app.render.chat_panes.get_mut(&target_tab)
        {
            render.scrollbar_dragging = true;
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

    match ev.kind {
        MouseEventKind::ScrollUp => chat.scroll_up(),
        MouseEventKind::ScrollDown => chat.scroll_down(),
        _ => {}
    }
}

/// Scrolls `tab` to where screen `row` falls on its scrollbar track, clamped
/// to the track's ends. False when the pane has nothing to scroll.
fn scroll_to_scrollbar_row(app: &mut App, tab: crate::model::chat::ChatTabId, row: u16) -> bool {
    let track = app
        .render
        .chat_panes
        .get(&tab)
        .map(|render| render.scrollbar_area)
        .unwrap_or_default();
    let Some(chat) = app
        .chat_workspace_mut()
        .and_then(|workspace| workspace.tab_mut(tab))
        .map(|tab| &mut tab.chat)
    else {
        return false;
    };
    if chat.max_scroll == 0 || track.height == 0 {
        return false;
    }
    let row = row.saturating_sub(track.y) as usize;
    let track_end = track.height as usize - 1;
    // A one-row track has nowhere to travel and pins to the bottom.
    let new_scroll = row
        .min(track_end)
        .saturating_mul(chat.max_scroll)
        .checked_div(track_end)
        .unwrap_or(chat.max_scroll);
    chat.scroll = new_scroll.min(chat.max_scroll);
    chat.auto_scroll = chat.scroll >= chat.max_scroll;
    true
}

#[cfg(test)]
mod tests {
    use super::test_support::{
        FailBackend, HangBackend, ProbeThenHangBackend, ProbeTool, pending_confirmation_for_test,
        test_app, test_root,
    };
    use super::*;

    use koteli_core::chat::ConfirmationAction;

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

    #[test]
    fn a_pointer_move_draws_a_frame_only_when_it_changes_a_hover() {
        use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        use ratatui::{Terminal, backend::TestBackend, layout::Position};

        let moved = |app: &mut App, pos: Position| {
            crate::event::handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Moved,
                    column: pos.x,
                    row: pos.y,
                    modifiers: KeyModifiers::NONE,
                },
                app,
            )
        };
        let root = test_root("hover-frames");
        let mut app = test_app(&root);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| crate::view::draw(f, &mut app)).unwrap();
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let label = app.render.chat_panes[&tab].version_area.unwrap();
        let blank = Position::new(0, label.y.saturating_sub(3));
        assert!(!label.contains(blank));

        assert!(
            !moved(&mut app, blank),
            "nothing hoverable under the pointer"
        );
        assert!(!moved(&mut app, Position::new(1, blank.y)), "still nothing");
        assert!(
            moved(&mut app, Position::new(label.x, label.y)),
            "onto the label"
        );
        assert!(
            !moved(&mut app, Position::new(label.x + 1, label.y)),
            "along the same label"
        );
        assert!(moved(&mut app, blank), "off the label");
        assert_eq!(
            app.render.chat_panes[&tab].hovered_position,
            Some(blank),
            "a move that draws nothing still records the pointer"
        );

        app.mode = Mode::TaskList;
        assert!(moved(&mut app, blank), "other screens redraw on every move");
    }

    #[test]
    fn the_new_session_version_label_brightens_on_hover_and_opens_about() {
        use crate::theme::theme;
        use crossterm::event::{
            KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };
        use ratatui::{
            Terminal, backend::TestBackend, buffer::Buffer, layout::Position, style::Modifier,
        };

        fn draw(app: &mut App) -> Buffer {
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal
                .draw(|f| crate::view::draw(f, app))
                .unwrap()
                .buffer
                .clone()
        }
        fn text(buffer: &Buffer) -> String {
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        fn mouse(app: &mut App, kind: MouseEventKind, pos: Position) {
            on_mouse(
                app,
                &MouseEvent {
                    kind,
                    column: pos.x,
                    row: pos.y,
                    modifiers: KeyModifiers::NONE,
                },
            );
        }

        let root = test_root("version-label");
        let mut app = test_app(&root);
        let label = concat!("v", env!("CARGO_PKG_VERSION"));

        let buffer = draw(&mut app);
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let area = app.render.chat_panes[&tab]
            .version_area
            .expect("a new session page with room shows the version");
        let at = Position::new(area.x, area.y);
        let row: String = (area.x..area.x + area.width)
            .map(|x| buffer[(x, area.y)].symbol())
            .collect();
        assert_eq!(row, label);
        assert_eq!(buffer[(at.x, at.y)].fg, theme().muted);

        mouse(&mut app, MouseEventKind::Moved, at);
        let buffer = draw(&mut app);
        assert_eq!(buffer[(at.x, at.y)].fg, theme().text);
        assert!(buffer[(at.x, at.y)].modifier.contains(Modifier::BOLD));

        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
        assert!(app.chat_model().unwrap().show_about);
        let screen = text(&draw(&mut app));
        assert!(screen.contains(" About "), "{screen}");
        assert!(screen.contains("https://github.com/ko-k1/kxai/issues"));

        // Typing goes nowhere while the pane is open; Esc closes it.
        on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        );
        assert!(app.chat_model().unwrap().input.is_empty());
        on_key(&mut app, &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.chat_model().unwrap().show_about);

        // A click anywhere closes it too.
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
        assert!(app.chat_model().unwrap().show_about);
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            Position::new(1, 1),
        );
        assert!(!app.chat_model().unwrap().show_about);
        assert!(!text(&draw(&mut app)).contains(" About "));

        let _ = std::fs::remove_dir_all(root);
    }

    fn status_rows(app: &mut App) -> Vec<String> {
        use ratatui::{Terminal, backend::TestBackend};
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = terminal
            .draw(|f| crate::view::draw(f, app))
            .unwrap()
            .buffer
            .clone();
        (0..24)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn the_status_bar_is_one_row_until_developer_mode_adds_the_hint_row() {
        let root = test_root("status-rows");
        let mut app = test_app(&root);
        app.apply_tui_preferences(TuiPreferences::default());
        app.session.terminal_dir = "/tmp/status-dir".into();

        let rows = status_rows(&mut app);
        let last = &rows[23];
        assert!(last.starts_with(" /tmp/status-dir"), "{last:?}");
        assert!(
            last.trim_end()
                .ends_with(|c: char| c.is_ascii_digit() || c == '?')
        );
        assert!(last.contains("ctx "), "{last:?}");
        let screen = rows.join("\n");
        assert!(!screen.contains("Looking for daemon"), "{screen}");
        assert!(!screen.contains("[/] commands"), "{screen}");

        app.apply_tui_preferences(TuiPreferences {
            ui: crate::app::UiPreferences {
                developer_mode: true,
                ..crate::app::UiPreferences::default()
            },
            ..TuiPreferences::default()
        });
        let rows = status_rows(&mut app);
        assert!(rows[22].starts_with(" /tmp/status-dir"), "{:?}", rows[22]);
        assert!(rows[22].contains("ctx "), "{:?}", rows[22]);
        assert!(rows[23].contains("[Enter] send"), "{:?}", rows[23]);
        assert!(!rows[23].contains("status-dir"), "{:?}", rows[23]);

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
                .contains("draft kept")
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
            chat.viewport_rows = 5;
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
        assert_eq!(
            app.chat_model().unwrap().scroll,
            5,
            "a page is the viewport less two rows"
        );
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

    fn drive_to_idle(chat: &mut crate::model::chat::ChatModel) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for _ in 0..200 {
                tokio::task::yield_now().await;
                chat.poll_events();
                if !chat.agent_busy {
                    break;
                }
            }
        });
    }

    fn live_footer_text(app: &App) -> String {
        use crate::model::chat::ChatEntryKind;
        app.chat_model()
            .unwrap()
            .entries
            .iter()
            .rev()
            .find(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .expect("a turn-end footer should be staged")
            .text
            .clone()
    }

    fn restored_footer_texts(
        root: &std::path::Path,
        session_id: uuid::Uuid,
    ) -> (Vec<String>, crate::session::SessionStore) {
        use crate::model::chat::{ChatEntryKind, ChatModel};
        use crate::session::SessionStore;
        use std::sync::Arc;

        let store = SessionStore::new(root);
        let info = store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .clone();
        let messages = store.load_messages(session_id);
        let footers = store.load_turn_footers(session_id);
        let mut reopened = ChatModel::new(
            Arc::new(super::test_support::NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        reopened.restore_session(
            messages,
            info.token_usage,
            info.last_telemetry.clone(),
            info.auto_compact_override,
            footers,
            info.compact_head,
        );
        let rendered = reopened
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .map(|entry| entry.text.clone())
            .collect();
        (rendered, store)
    }

    #[test]
    fn two_completed_turns_restore_each_footer_after_its_own_turn() {
        use crate::model::chat::{ChatEntryKind, ChatModel};
        use crate::session::SessionStore;
        use std::sync::Arc;

        let root = test_root("footer-reopen-two-turns");
        let mut app = test_app(&root);
        for prompt in ["first", "second"] {
            app.chat_model_mut().unwrap().send(prompt.into());
            drive_to_idle(app.chat_model_mut().unwrap());
        }
        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");

        let store = SessionStore::new(&root);
        let info = store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .clone();
        let mut reopened = ChatModel::new(
            Arc::new(super::test_support::NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        reopened.restore_session(
            store.load_messages(session_id),
            info.token_usage,
            info.last_telemetry.clone(),
            info.auto_compact_override,
            store.load_turn_footers(session_id),
            info.compact_head,
        );
        let order: Vec<String> = reopened
            .entries
            .iter()
            .filter_map(|entry| match entry.kind {
                ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
                ChatEntryKind::ResponseFooter => Some("footer".to_string()),
                _ => None,
            })
            .collect();
        // Each agent end-turn marker stays with its own turn after reopen —
        // never stacked at the session bottom.
        assert_eq!(
            order,
            vec![
                "user:first".to_string(),
                "footer".to_string(),
                "user:second".to_string(),
                "footer".to_string(),
            ],
            "reopened entry order: {order:?}"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn completed_turn_footer_survives_close_and_reopen() {
        let root = test_root("footer-reopen-done");
        let mut app = test_app(&root);
        app.chat_model_mut().unwrap().send("hello footer".into());
        drive_to_idle(app.chat_model_mut().unwrap());

        let live = live_footer_text(&app);
        assert!(!live.contains("interrupted"));
        assert!(!live.contains("error:"));

        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");

        let (restored, store) = restored_footer_texts(&root, session_id);
        assert!(!store.load_messages(session_id).is_empty());
        assert_eq!(restored, vec![live]);
        // A completed turn leaves no staged retry behind.
        assert_eq!(store.load_pending_retry(session_id), None);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn queued_turn_survives_close_before_worker_starts() {
        use crate::model::chat::{ChatEntryKind, ChatModel};
        use std::sync::Arc;

        let root = test_root("queued-turn-reopen");
        let mut app = test_app(&root);
        // Send without polling: the worker never starts, no output exists.
        app.chat_model_mut().unwrap().send("early prompt".into());

        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");

        // The write-ahead sidecar carries the prompt even though the turn
        // never ran.
        let mut store = crate::session::SessionStore::new(&root);
        let staged = store
            .load_pending_retry(session_id)
            .expect("queued prompt staged");
        assert!(staged.messages.iter().any(|m| m.content == "early prompt"));

        // Reopen offers it as retryable.
        let (recovered, error) = store.load_recoverable_turn(session_id);
        assert_eq!(error, None);
        let prepared = recovered.expect("queued prompt recoverable");
        let mut reopened = ChatModel::new(
            Arc::new(super::test_support::NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        reopened.restore_session(
            store.load_messages(session_id),
            0,
            None,
            None,
            store.load_turn_footers(session_id),
            0,
        );
        reopened.restore_retryable_turn(prepared);
        assert!(
            reopened
                .entries
                .iter()
                .any(|entry| entry.kind == ChatEntryKind::UserMessage
                    && entry.text == "early prompt")
        );
        assert!(
            reopened
                .notifications
                .iter()
                .any(|notice| notice.text.contains("Recovered an incomplete turn"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn error_turn_footer_and_prompt_survive_close_and_reopen() {
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        let root = test_root("footer-reopen-error");
        let mut app = test_app(&root);
        let failing = crate::model::chat::ChatModel::new(
            Arc::new(FailBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(failing);
        app.chat_model_mut().unwrap().send("failing prompt".into());
        drive_to_idle(app.chat_model_mut().unwrap());

        let live = live_footer_text(&app);
        assert!(live.contains("error:"));
        // The errored prompt merges into history (as on interrupt) so its
        // footer anchors after it, and is staged for the retry sidecar.
        assert_eq!(
            app.chat_model()
                .unwrap()
                .messages
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            vec!["failing prompt"]
        );
        assert!(app.chat_model().unwrap().retry_turn_needs_sync());

        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");

        // Close + reopen: prompt in history, error footer after it, retry
        // still staged in the sidecar.
        let (restored, mut store) = restored_footer_texts(&root, session_id);
        assert_eq!(restored, vec![live.clone()]);
        assert_eq!(store.load_messages(session_id).len(), 1);
        // Untitled at creation (input already consumed): the title falls
        // back to the staged retry prompt instead of staying blank.
        let title = store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .title
            .clone();
        assert_eq!(title, "failing prompt");
        let staged = store
            .load_pending_retry(session_id)
            .expect("errored prompt staged");
        assert!(
            staged
                .messages
                .iter()
                .any(|m| m.content == "failing prompt")
        );

        // Reopen recovery offers the errored prompt as retryable.
        let (recovered_turn, recovery_error) = store.load_recoverable_turn(session_id);
        assert_eq!(recovery_error, None);
        let prepared = recovered_turn.expect("errored prompt is recoverable");
        assert!(
            prepared
                .messages
                .iter()
                .any(|m| m.content == "failing prompt")
        );

        // A second close without retrying still offers the prompt: the
        // sidecar is only cleared by completion or a new turn.
        let reloaded = crate::session::SessionStore::new(&root);
        let again = reloaded
            .load_pending_retry(session_id)
            .expect("retry survives repeated reopens");
        assert!(again.messages.iter().any(|m| m.content == "failing prompt"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn retry_queue_slot_never_becomes_the_session_title() {
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        let root = test_root("retry-title");
        let mut app = test_app(&root);
        let failing = crate::model::chat::ChatModel::new(
            Arc::new(FailBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(failing);
        app.chat_model_mut().unwrap().send("real prompt".into());
        drive_to_idle(app.chat_model_mut().unwrap());

        // Queue "/retry" on the still-untitled session, then sync before the
        // worker starts: the "retry" slot carries no prompt text, so the
        // title must fall back to the staged retry prompt.
        app.chat_model_mut().unwrap().retry_last_input();
        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");
        let title = app
            .session
            .store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .title
            .clone();
        assert_eq!(title, "real prompt");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn quit_mid_turn_keeps_the_turn_work_log_across_reopen() {
        use crate::model::chat::{ChatEntryKind, ChatModel, ToolActionState};
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        let root = test_root("work-log-reopen-quit");
        let mut app = test_app(&root);
        let tools: Vec<Arc<dyn koteli_core::tool::Tool>> = vec![Arc::new(ProbeTool)];
        app.set_chat_model(ChatModel::new(
            Arc::new(ProbeThenHangBackend::default()),
            tools,
            ChatConfig::default(),
        ));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            app.chat_model_mut().unwrap().send("inspect".into());
            for _ in 0..200 {
                tokio::task::yield_now().await;
                let chat = app.chat_model_mut().unwrap();
                chat.poll_events();
                if chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry.action, Some(ToolActionState::Finished { .. })))
                {
                    break;
                }
            }
            // Quitting interrupts the busy turn and flushes it to disk.
            app.sync_chat_session_for_quit();
        });
        let session_id = app.session.store.current_id.expect("session created");

        let store = crate::session::SessionStore::new(&root);
        let footers = store.load_turn_footers(session_id);
        assert_eq!(footers.len(), 1);
        assert!(
            !footers[0].log.is_empty(),
            "work log persisted: {footers:?}"
        );
        let mut reopened = ChatModel::new(
            Arc::new(super::test_support::NoopBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        reopened.restore_session(store.load_messages(session_id), 0, None, None, footers, 0);

        let rows: Vec<String> = reopened
            .entries
            .iter()
            .filter_map(|entry| match (&entry.kind, &entry.action) {
                (ChatEntryKind::UserMessage, _) => Some(format!("user:{}", entry.text)),
                (ChatEntryKind::Thought { .. }, _) => Some(format!("thought:{}", entry.text)),
                (ChatEntryKind::ToolCall, Some(ToolActionState::Finished { output, .. })) => {
                    Some(format!("tool:{output}"))
                }
                (ChatEntryKind::ResponseFooter, _) => Some("footer".into()),
                _ => None,
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                "user:inspect",
                "thought:planning the probe",
                "tool:probe output",
                "footer",
            ]
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_turn_keeps_footer_and_retryable_prompt_across_reopen() {
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        let root = test_root("footer-reopen-interrupt");
        let mut app = test_app(&root);
        let hanging = crate::model::chat::ChatModel::new(
            Arc::new(HangBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(hanging);
        // `start_processing` spawns the worker, so the turn start needs a
        // Tokio context even though the backend never resolves.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            app.chat_model_mut().unwrap().send("hang prompt".into());
            // Let the worker start, then interrupt mid-turn.
            app.chat_model_mut().unwrap().poll_events();
            assert!(app.chat_model().unwrap().agent_busy);
            app.chat_model_mut().unwrap().interrupt();
        });

        let live = live_footer_text(&app);
        assert!(live.ends_with("interrupted"));
        // The interrupted prompt merges into history immediately (never
        // stranded outside `messages`), with the sidecar staged for retry.
        assert_eq!(
            app.chat_model()
                .unwrap()
                .messages
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            vec!["hang prompt"]
        );
        assert!(app.chat_model().unwrap().retry_turn_needs_sync());

        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");

        // Close + reopen: prompt in history, interrupted footer after it,
        // retry still staged on disk.
        let (restored, mut store) = restored_footer_texts(&root, session_id);
        assert_eq!(restored, vec![live.clone()]);
        assert!(
            store
                .load_messages(session_id)
                .iter()
                .any(|s| s.message.content == "hang prompt")
        );
        let staged = store
            .load_pending_retry(session_id)
            .expect("interrupted prompt staged");
        assert!(staged.messages.iter().any(|m| m.content == "hang prompt"));

        // Reopen recovery offers the interrupted prompt as retryable.
        let (recovered_turn, recovery_error) = store.load_recoverable_turn(session_id);
        assert_eq!(recovery_error, None);
        let prepared = recovered_turn.expect("interrupted prompt is recoverable");
        assert!(prepared.messages.iter().any(|m| m.content == "hang prompt"));

        // A second close without retrying still offers the prompt.
        let again = crate::session::SessionStore::new(&root)
            .load_pending_retry(session_id)
            .expect("retry survives repeated reopens");
        assert!(again.messages.iter().any(|m| m.content == "hang prompt"));

        let info = store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .clone();
        let mut reopened = crate::model::chat::ChatModel::new(
            Arc::new(super::test_support::NoopBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        reopened.restore_session(
            store.load_messages(session_id),
            info.token_usage,
            info.last_telemetry.clone(),
            info.auto_compact_override,
            store.load_turn_footers(session_id),
            info.compact_head,
        );
        reopened.restore_retryable_turn(prepared);
        use crate::model::chat::ChatEntryKind;
        let rendered: Vec<String> = reopened
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .map(|entry| entry.text.clone())
            .collect();
        assert_eq!(rendered, vec![live]);
        // The prompt renders once from history; the suffix-aware restore
        // must not append it a second time.
        assert_eq!(
            reopened
                .entries
                .iter()
                .filter(
                    |entry| entry.kind == ChatEntryKind::UserMessage && entry.text == "hang prompt"
                )
                .count(),
            1
        );
        assert!(
            reopened
                .notifications
                .iter()
                .any(|notice| notice.text.contains("Recovered an incomplete turn"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn double_interrupt_with_syncs_keeps_prompt_through_reopens() {
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        let root = test_root("double-interrupt-syncs");
        let mut app = test_app(&root);
        let hanging = crate::model::chat::ChatModel::new(
            Arc::new(HangBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(hanging);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // Production rhythm: a sync tick runs between every user action.
        runtime.block_on(async {
            app.chat_model_mut().unwrap().send("double".into());
            app.sync_chat_session();
            app.chat_model_mut().unwrap().poll_events();
            app.sync_chat_session();
            app.chat_model_mut().unwrap().interrupt();
            app.sync_chat_session();
            app.chat_model_mut().unwrap().retry_last_input();
            app.sync_chat_session();
            app.chat_model_mut().unwrap().poll_events();
            app.sync_chat_session();
            app.chat_model_mut().unwrap().interrupt();
            app.sync_chat_session();
        });

        let session_id = app.session.store.current_id.expect("session created");

        // Both reopens render the prompt once with both interrupted markers,
        // exactly like load_chat_session_model does.
        use crate::model::chat::ChatEntryKind;
        for _ in 0..2 {
            let mut store = crate::session::SessionStore::new(&root);
            let info = store
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap()
                .clone();
            let (recovered, recovery_error) = store.load_recoverable_turn(session_id);
            assert_eq!(recovery_error, None);
            assert!(recovered.is_some());
            let mut reopened = crate::model::chat::ChatModel::new(
                Arc::new(super::test_support::NoopBackend),
                Vec::new(),
                koteli_core::chat::ChatConfig::default(),
            );
            reopened.restore_session(
                store.load_messages(session_id),
                info.token_usage,
                info.last_telemetry.clone(),
                info.auto_compact_override,
                store.load_turn_footers(session_id),
                info.compact_head,
            );
            if let Some(retry) = recovered {
                reopened.restore_retryable_turn(retry);
            }
            let texts: Vec<String> = reopened
                .entries
                .iter()
                .filter(|e| {
                    e.kind == ChatEntryKind::UserMessage || e.kind == ChatEntryKind::ResponseFooter
                })
                .map(|e| e.text.clone())
                .collect();
            assert_eq!(
                texts.iter().filter(|t| *t == "double").count(),
                1,
                "prompt visible exactly once: {texts:?}"
            );
            assert_eq!(
                texts.iter().filter(|t| t.ends_with("interrupted")).count(),
                2,
                "both markers visible: {texts:?}"
            );
        }

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn continuous_interrupts_keep_every_footer_through_reopen() {
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        let root = test_root("continuous-interrupt");
        let mut app = test_app(&root);
        let hanging = crate::model::chat::ChatModel::new(
            Arc::new(HangBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(hanging);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            // Turn 1 interrupted.
            app.chat_model_mut().unwrap().send("first".into());
            app.chat_model_mut().unwrap().poll_events();
            app.chat_model_mut().unwrap().interrupt();
            // Retry it, interrupt again.
            app.chat_model_mut().unwrap().retry_last_input();
            app.chat_model_mut().unwrap().poll_events();
            app.chat_model_mut().unwrap().poll_events();
            app.chat_model_mut().unwrap().interrupt();
        });

        use crate::model::chat::ChatEntryKind;
        let live: Vec<String> = app
            .chat_model()
            .unwrap()
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .map(|entry| entry.text.clone())
            .collect();
        // Both interrupts are recorded; each keeps its status.
        assert_eq!(live.len(), 2);
        assert!(live.iter().all(|footer| footer.ends_with("interrupted")));

        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");
        let (restored, _) = restored_footer_texts(&root, session_id);
        assert_eq!(restored, live);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_then_successful_turn_keeps_first_prompt_after_reopen() {
        use async_trait::async_trait;
        use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
        use koteli_core::tool::{ChatMessage, ToolDef};
        use std::sync::Arc;

        struct HangFirstBackend;

        #[async_trait]
        impl ChatBackend for HangFirstBackend {
            async fn chat(
                &self,
                messages: &[ChatMessage],
                _system_prompt: Option<&str>,
                _tools: &[ToolDef],
            ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
                // Deterministic regardless of task scheduling: only the
                // first turn's exact conversation hangs; the merged
                // second turn ([first, second]) completes.
                if messages.len() == 1 && messages[0].content == "first prompt" {
                    std::future::pending().await
                } else {
                    Ok(ChatResponse {
                        content: String::new(),
                        reasoning: String::new(),
                        reasoning_signature: None,
                        provider_state: None,
                        tool_calls: Vec::new(),
                        token_usage: 0,
                        telemetry: None,
                    })
                }
            }
        }

        let root = test_root("interrupt-then-success");
        let mut app = test_app(&root);
        let hanging = crate::model::chat::ChatModel::new(
            Arc::new(HangFirstBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(hanging);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            // First turn: sent, then immediately interrupted with no output.
            app.chat_model_mut().unwrap().send("first prompt".into());
            app.chat_model_mut().unwrap().poll_events();
            assert!(app.chat_model().unwrap().agent_busy);
            app.chat_model_mut().unwrap().interrupt();
            // Second turn runs normally to completion.
            app.chat_model_mut().unwrap().send("second prompt".into());
            for _ in 0..200 {
                tokio::task::yield_now().await;
                app.chat_model_mut().unwrap().poll_events();
                if !app.chat_model().unwrap().agent_busy {
                    break;
                }
            }
            assert!(!app.chat_model().unwrap().agent_busy);
        });

        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");

        // Both prompts persisted exactly once; the sidecar is clear.
        let store = crate::session::SessionStore::new(&root);
        let contents: Vec<String> = store
            .load_messages(session_id)
            .iter()
            .map(|s| s.message.content.clone())
            .collect();
        assert_eq!(contents.iter().filter(|c| *c == "first prompt").count(), 1);
        assert!(contents.contains(&"second prompt".to_string()));
        assert_eq!(store.load_pending_retry(session_id), None);

        // Reopen renders the first prompt with its interrupted marker,
        // followed by the successful turn — in order.
        let (restored, _) = restored_footer_texts(&root, session_id);
        assert_eq!(restored.len(), 2);
        assert!(restored[0].ends_with("interrupted"));
        assert!(!restored[1].contains("interrupted") && !restored[1].contains("error:"));
        let reopened_messages: Vec<String> = {
            use crate::model::chat::{ChatEntryKind, ChatModel};
            let info = store
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .unwrap()
                .clone();
            let mut reopened = ChatModel::new(
                Arc::new(super::test_support::NoopBackend),
                Vec::new(),
                ChatConfig::default(),
            );
            reopened.restore_session(
                store.load_messages(session_id),
                info.token_usage,
                info.last_telemetry.clone(),
                info.auto_compact_override,
                store.load_turn_footers(session_id),
                info.compact_head,
            );
            // First prompt, interrupted marker, second prompt, success
            // marker — in that order, with no duplicated first prompt.
            let texts: Vec<String> = reopened
                .entries
                .iter()
                .filter(|entry| {
                    entry.kind == ChatEntryKind::UserMessage
                        || entry.kind == ChatEntryKind::ResponseFooter
                })
                .map(|entry| entry.text.clone())
                .collect();
            let first = texts.iter().position(|t| *t == "first prompt").unwrap();
            let intr = texts
                .iter()
                .position(|t| t.ends_with("interrupted"))
                .unwrap();
            let second = texts.iter().position(|t| *t == "second prompt").unwrap();
            assert!(first < intr && intr < second, "order: {texts:?}");
            assert_eq!(
                texts.iter().filter(|t| *t == "first prompt").count(),
                1,
                "no duplicated first prompt: {texts:?}"
            );
            reopened
                .messages
                .iter()
                .map(|m| m.content.clone())
                .collect()
        };
        assert_eq!(
            reopened_messages
                .iter()
                .filter(|c| *c == "first prompt")
                .count(),
            1
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// Succeeds every turn except the one whose newest prompt is `second prompt`.
    struct FailSecondBackend;

    #[async_trait::async_trait]
    impl koteli_core::chat::ChatBackend for FailSecondBackend {
        async fn chat(
            &self,
            messages: &[koteli_core::tool::ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[koteli_core::tool::ToolDef],
        ) -> Result<koteli_core::chat::ChatResponse, koteli_core::chat::ChatFailure> {
            if messages
                .last()
                .is_some_and(|message| message.content == "second prompt")
            {
                return Err(koteli_core::chat::ChatFailure::invalid("boom"));
            }
            Ok(koteli_core::chat::ChatResponse {
                content: "ok".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    /// Drive one turn to completion with a sync tick after every step,
    /// matching the production event loop.
    async fn run_synced_turn(app: &mut crate::app::App, prompt: &str) {
        app.chat_model_mut().unwrap().send(prompt.into());
        app.sync_chat_session();
        for _ in 0..200 {
            tokio::task::yield_now().await;
            app.chat_model_mut().unwrap().poll_events();
            app.sync_chat_session();
            if !app.chat_model().unwrap().agent_busy && !app.chat_model().unwrap().has_queued_turn()
            {
                break;
            }
        }
        assert!(!app.chat_model().unwrap().agent_busy);
    }

    /// Reopen exactly like `load_chat_session_model` (including retry
    /// recovery) and list prompts and footers in render order.
    fn reopened_prompts_and_footers(root: &std::path::Path, session_id: uuid::Uuid) -> Vec<String> {
        use crate::model::chat::{ChatEntryKind, ChatModel};

        let mut store = crate::session::SessionStore::new(root);
        let info = store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .clone();
        let (recovered, recovery_error) = store.load_recoverable_turn(session_id);
        assert_eq!(recovery_error, None);
        let mut reopened = ChatModel::new(
            std::sync::Arc::new(super::test_support::NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        reopened.restore_session(
            store.load_messages(session_id),
            info.token_usage,
            info.last_telemetry.clone(),
            info.auto_compact_override,
            store.load_turn_footers(session_id),
            info.compact_head,
        );
        if let Some(retry) = recovered {
            reopened.restore_retryable_turn(retry);
        }
        reopened
            .entries
            .iter()
            .filter_map(|entry| match entry.kind {
                ChatEntryKind::UserMessage => Some(entry.text.clone()),
                ChatEntryKind::ResponseFooter if entry.text.contains("error:") => {
                    Some("<error footer>".into())
                }
                ChatEntryKind::ResponseFooter => Some("<footer>".into()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn errored_turn_after_success_keeps_footer_below_its_prompt_after_reopen() {
        let root = test_root("success-then-error");
        let mut app = test_app(&root);
        app.set_chat_model(crate::model::chat::ChatModel::new(
            std::sync::Arc::new(FailSecondBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        ));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            run_synced_turn(&mut app, "first prompt").await;
            run_synced_turn(&mut app, "second prompt").await;
        });
        let session_id = app.session.store.current_id.expect("session created");

        let expected = vec![
            "first prompt".to_string(),
            "<footer>".into(),
            "second prompt".into(),
            "<error footer>".into(),
        ];
        // Stable across repeated reopens, and the retry is still offered.
        for _ in 0..2 {
            assert_eq!(reopened_prompts_and_footers(&root, session_id), expected);
        }
        assert!(
            crate::session::SessionStore::new(&root)
                .load_pending_retry(session_id)
                .is_some_and(|retry| retry
                    .messages
                    .iter()
                    .any(|message| message.content == "second prompt"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn new_turn_after_errored_turn_keeps_every_footer_in_order_after_reopen() {
        let root = test_root("error-then-new-turn");
        let mut app = test_app(&root);
        app.set_chat_model(crate::model::chat::ChatModel::new(
            std::sync::Arc::new(FailSecondBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        ));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            run_synced_turn(&mut app, "first prompt").await;
            run_synced_turn(&mut app, "second prompt").await;
            // The error footer is already on disk when the next turn starts.
            run_synced_turn(&mut app, "third prompt").await;
        });
        let session_id = app.session.store.current_id.expect("session created");

        assert_eq!(
            reopened_prompts_and_footers(&root, session_id),
            vec![
                "first prompt".to_string(),
                "<footer>".into(),
                "second prompt".into(),
                "<error footer>".into(),
                "third prompt".into(),
                "<footer>".into(),
            ]
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn repeated_interrupts_then_success_keep_everything_in_order() {
        use async_trait::async_trait;
        use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
        use koteli_core::tool::{ChatMessage, ToolDef};
        use std::sync::Arc;

        struct HangShortBackend;

        #[async_trait]
        impl ChatBackend for HangShortBackend {
            async fn chat(
                &self,
                messages: &[ChatMessage],
                _system_prompt: Option<&str>,
                _tools: &[ToolDef],
            ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
                // Deterministic regardless of task scheduling: conversations
                // shorter than the full "hello" exchange never resolve, so
                // the first four single-char turns hang and only the final
                // five-message turn completes.
                if messages.len() < 5 {
                    std::future::pending().await
                } else {
                    Ok(ChatResponse {
                        content: "done".into(),
                        reasoning: String::new(),
                        reasoning_signature: None,
                        provider_state: None,
                        tool_calls: Vec::new(),
                        token_usage: 0,
                        telemetry: None,
                    })
                }
            }
        }

        let root = test_root("repeated-interrupts");
        let mut app = test_app(&root);
        let hanging = crate::model::chat::ChatModel::new(
            Arc::new(HangShortBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(hanging);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for prompt in ["h", "e", "l", "l"] {
                app.chat_model_mut().unwrap().send(prompt.into());
                app.chat_model_mut().unwrap().poll_events();
                assert!(app.chat_model().unwrap().agent_busy);
                app.chat_model_mut().unwrap().interrupt();
            }
            app.chat_model_mut().unwrap().send("o".into());
            for _ in 0..200 {
                tokio::task::yield_now().await;
                app.chat_model_mut().unwrap().poll_events();
                if !app.chat_model().unwrap().agent_busy {
                    break;
                }
            }
            assert!(!app.chat_model().unwrap().agent_busy);
        });

        // Live transcript: each prompt with its interrupted marker, then the
        // final prompt with the success marker.
        use crate::model::chat::ChatEntryKind;
        let live: Vec<(bool, String)> = app
            .chat_model()
            .unwrap()
            .entries
            .iter()
            .filter(|entry| {
                entry.kind == ChatEntryKind::UserMessage
                    || entry.kind == ChatEntryKind::ResponseFooter
            })
            .map(|entry| (entry.kind == ChatEntryKind::UserMessage, entry.text.clone()))
            .collect();
        let users: Vec<&str> = live
            .iter()
            .filter(|(is_user, _)| *is_user)
            .map(|(_, t)| t.as_str())
            .collect();
        assert_eq!(users, vec!["h", "e", "l", "l", "o"]);
        let footers: Vec<&str> = live
            .iter()
            .filter(|(is_user, _)| !is_user)
            .map(|(_, t)| t.as_str())
            .collect();
        assert_eq!(footers.len(), 5);
        assert!(footers[..4].iter().all(|f| f.ends_with("interrupted")));
        assert!(!footers[4].contains("interrupted") && !footers[4].contains("error:"));

        app.sync_chat_session();
        let session_id = app.session.store.current_id.expect("session created");

        // Reopen renders the identical sequence with every prompt exactly once.
        let store = crate::session::SessionStore::new(&root);
        let info = store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .clone();
        let mut reopened = crate::model::chat::ChatModel::new(
            Arc::new(super::test_support::NoopBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        reopened.restore_session(
            store.load_messages(session_id),
            info.token_usage,
            info.last_telemetry.clone(),
            info.auto_compact_override,
            store.load_turn_footers(session_id),
            info.compact_head,
        );
        let texts: Vec<(bool, String)> = reopened
            .entries
            .iter()
            .filter(|entry| {
                entry.kind == ChatEntryKind::UserMessage
                    || entry.kind == ChatEntryKind::ResponseFooter
            })
            .map(|entry| (entry.kind == ChatEntryKind::UserMessage, entry.text.clone()))
            .collect();
        assert_eq!(texts, live);
        assert_eq!(store.load_pending_retry(session_id), None);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bare_esc_stays_in_chat_instead_of_opening_tasks() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("esc-stays-in-chat");
        let mut app = test_app(&root);
        assert!(matches!(app.mode, Mode::Chat));

        // WHY: bare Esc must not leave the chat start page for tasks.
        assert!(!on_key(
            &mut app,
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        ));
        assert!(matches!(app.mode, Mode::Chat));

        let _ = std::fs::remove_dir_all(root);
    }

    /// Launches like the in-process launcher but, like the daemon's, says
    /// its turns outlive the client.
    struct DaemonLikeTurns(crate::model::chat::InProcessTurns);

    impl crate::model::chat::TurnLauncher for DaemonLikeTurns {
        fn launch(
            &self,
            request: crate::model::chat::TurnRequest,
        ) -> crate::model::chat::TurnStream {
            self.0.launch(request)
        }

        fn outlives_client(&self) -> bool {
            true
        }
    }

    /// The table of what quitting does to a busy tab (ADR-0015): a turn this
    /// TUI runs in the daemon is left running and named in the notice; an
    /// in-process turn, and another client's turn this tab only watched, are
    /// interrupted here and never cancelled in the daemon.
    #[test]
    fn quit_leaves_daemon_turns_running_and_says_so() {
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        #[derive(Clone, Copy, Debug)]
        enum Turn {
            Daemon,
            InProcess,
            Observed,
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        for turn in [Turn::Daemon, Turn::InProcess, Turn::Observed] {
            let root = test_root(&format!("quit-{turn:?}").to_lowercase());
            let mut app = test_app(&root);
            let chat = match turn {
                Turn::Daemon => crate::model::chat::ChatModel::with_launcher(
                    Arc::new(DaemonLikeTurns(crate::model::chat::InProcessTurns::new(
                        Arc::new(HangBackend),
                        Vec::new(),
                    ))),
                    Vec::new(),
                    ChatConfig::default(),
                ),
                Turn::InProcess | Turn::Observed => crate::model::chat::ChatModel::new(
                    Arc::new(HangBackend),
                    Vec::new(),
                    ChatConfig::default(),
                ),
            };
            app.set_chat_model(chat);
            let chat = app.chat_model_mut().unwrap();
            if matches!(turn, Turn::Observed) {
                chat.bind_conversation(Some(uuid::Uuid::now_v7()));
                let (_events, event_rx) = tokio::sync::mpsc::channel(1);
                let (_result, result_rx) = tokio::sync::oneshot::channel();
                chat.observe_remote_turn(Vec::new(), event_rx, result_rx, tokio::spawn(async {}));
            } else {
                chat.send("long job".into());
                chat.poll_events();
            }
            app.sync_chat_session();
            assert!(app.chat_model().unwrap().agent_busy, "{turn:?}");

            let left_running = app.sync_chat_session_for_quit();
            let notice = app.take_quit_notice();

            match turn {
                Turn::Daemon => {
                    assert_eq!(left_running, ["long job"]);
                    // The daemon keeps the replay; a local one would offer
                    // to run the still-running turn a second time.
                    let session_id = app.session.store.current_id.expect("session created");
                    assert!(
                        crate::session::SessionStore::new(&root)
                            .load_pending_retry(session_id)
                            .is_none()
                    );
                    assert!(app.chat_model().unwrap().agent_busy, "never interrupted");
                    let notice = notice.expect("the user is told");
                    assert!(notice.contains("keeps running in kotelid"), "{notice}");
                    assert!(notice.contains("\"long job\""), "{notice}");
                    assert!(notice.contains("Esc"), "{notice}");
                }
                Turn::InProcess | Turn::Observed => {
                    assert!(left_running.is_empty(), "{turn:?}");
                    assert!(notice.is_none(), "{turn:?}");
                    assert!(!app.chat_model().unwrap().agent_busy, "{turn:?}");
                }
            }
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn quit_flush_interrupts_busy_turn_and_persists_everything() {
        use koteli_core::chat::ChatConfig;
        use std::sync::Arc;

        let root = test_root("quit-flush-busy");
        let mut app = test_app(&root);
        let hanging = crate::model::chat::ChatModel::new(
            Arc::new(HangBackend),
            Vec::new(),
            ChatConfig::default(),
        );
        app.set_chat_model(hanging);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            app.chat_model_mut().unwrap().send("quit prompt".into());
            app.chat_model_mut().unwrap().poll_events();
            assert!(app.chat_model().unwrap().agent_busy);
        });

        // The quit path interrupts first, then flushes in the same tick.
        app.sync_chat_session_for_quit();

        let session_id = app.session.store.current_id.expect("session created");
        let store = crate::session::SessionStore::new(&root);
        assert!(
            store
                .load_messages(session_id)
                .iter()
                .any(|s| s.message.content == "quit prompt")
        );
        let footers = store.load_turn_footers(session_id);
        assert_eq!(footers.len(), 1);
        assert_eq!(footers[0].status.as_deref(), Some("interrupted"));
        assert!(
            store
                .load_pending_retry(session_id)
                .is_some_and(|retry| retry.messages.iter().any(|m| m.content == "quit prompt"))
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sync_chat_session_persists_inactive_live_tabs() {
        use koteli_core::tool::ChatMessage;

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
        use koteli_core::tool::ChatMessage;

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

        // A drag that starts on the track keeps scrolling off its column,
        // clamped to the track's ends, until release.
        fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
            on_mouse(
                app,
                &MouseEvent {
                    kind,
                    column,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
            );
        }
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 79, 1);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), 50, 11);
        let second = app.chat_workspace().unwrap().tab(second_id).unwrap();
        assert_eq!(second.chat.scroll, 52);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), 10, 40);
        let second = app.chat_workspace().unwrap().tab(second_id).unwrap();
        assert_eq!(second.chat.scroll, 100);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), 10, 40);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), 50, 1);
        let second = app.chat_workspace().unwrap().tab(second_id).unwrap();
        assert_eq!(second.chat.scroll, 100, "a drag after release is free");
        assert!(!app.render.chat_panes[&second_id].scrollbar_dragging);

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
                kind: MouseEventKind::Moved,
                column: 50,
                row: 5,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(
            app.render
                .chat_panes
                .get(&second_id)
                .and_then(|render| render.hovered_position),
            Some(ratatui::layout::Position::new(50, 5)),
            "a moved event records the hover position so the row can be underlined"
        );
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
            .push(koteli_core::tool::ChatMessage::user("first saved message"));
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
    fn enter_on_a_partial_slash_command_runs_the_highlighted_command() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("slash-enter-partial");
        let mut app = test_app(&root);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.entries = vec![crate::model::chat::ChatEntry {
                kind: crate::model::chat::ChatEntryKind::Thought {
                    duration: None,
                    expanded: false,
                },
                text: "checking".into(),
                action: None,
            }];
            chat.input = "/det".into();
            chat.cursor = chat.input.len();
        }

        assert!(!on_key(&mut app, &enter));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.input, "");
        assert!(matches!(
            chat.entries[0].kind,
            crate::model::chat::ChatEntryKind::Thought { expanded: true, .. }
        ));
        assert!(
            !chat
                .notifications
                .iter()
                .any(|notice| notice.text.starts_with("Unknown command"))
        );

        // An unmatched name still reports an unknown command.
        {
            let chat = app.chat_model_mut().unwrap();
            // WHY: two keys within 50 ms read as a paste, whose Enter is a newline.
            chat.last_key_time = None;
            chat.input = "/wat".into();
            chat.cursor = chat.input.len();
        }
        assert!(!on_key(&mut app, &enter));
        assert!(
            app.chat_model()
                .unwrap()
                .notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /wat. Try /help.")
        );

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

    /// Drives a real frame so the click is aimed at the coordinates the view
    /// actually wrote, rather than a hand-built hit area that could drift from
    /// it without either layer noticing.
    #[test]
    fn sticky_row_click_jumps_to_scrolled_past_user_message() {
        use crate::model::chat::{ChatEntry, ChatEntryKind};
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        const WIDTH: u16 = 80;
        const HEIGHT: u16 = 24;

        let root = test_root("sticky-click-jump");
        let mut app = test_app(&root);
        let tab_id = app.chat_workspace().unwrap().focused_tab_id();

        // A reply long enough to push both prompts off the top of the viewport.
        {
            let workspace = app.chat_workspace_mut().unwrap();
            let chat = &mut workspace.tab_mut(tab_id).unwrap().chat;
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: "first prompt".into(),
                action: None,
            });
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: "reply 0".into(),
                action: None,
            });
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: "second prompt".into(),
                action: None,
            });
            chat.entries.extend((1..=40).map(|index| ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: format!("reply {index}"),
                action: None,
            }));
            chat.auto_scroll = true;
        }

        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
        terminal.draw(|f| crate::view::draw(f, &mut app)).unwrap();

        let pane = &app.render.chat_panes[&tab_id];
        let sticky = pane
            .sticky_user_msg_area
            .expect("a prompt scrolled out of view should pin a header");
        let scroll_target = pane
            .sticky_user_msg_scroll_target
            .expect("a pinned header carries the prompt's line offset");

        on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: sticky.x + sticky.width / 2,
                row: sticky.y,
                modifiers: KeyModifiers::NONE,
            },
        );

        {
            let chat = &app.chat_workspace().unwrap().tab(tab_id).unwrap().chat;
            assert_eq!(
                chat.scroll, scroll_target,
                "clicking the sticky row jumps scroll to the pinned prompt"
            );
            assert!(!chat.auto_scroll, "jumping to a prompt stops following");
        }

        // The jump is only useful if the prompt is on screen afterwards.
        terminal.draw(|f| crate::view::draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut rendered = String::new();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                rendered.push_str(buffer[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(
            rendered.contains("second prompt"),
            "the prompt jumped to should be visible: {rendered:?}"
        );

        let _ = std::fs::remove_dir_all(root);
    }
}
