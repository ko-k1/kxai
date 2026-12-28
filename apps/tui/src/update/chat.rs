mod agent_picker;
mod bash_input;
mod confirmation;
mod login;
mod model_picker;
mod mouse;
mod preferences;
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

use crate::app::App;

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
pub(crate) use mouse::{hover_targets, on_mouse};
use preferences::handle_statusbar_preferences_key;
use session_picker::handle_session_picker_key;
use shell_trigger::{is_control_c_key, is_control_q_key, should_open_shell_from_key};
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

/// Whether `tab`'s pane drew an agent's transcript in the chat's place in
/// the last frame: the transcript's keys and mouse then act on the agent's.
/// An open prompt's chosen button and whether it is typing an answer,
/// which has no buttons to slide between.
fn prompt_choice(prompt: &crate::model::chat::PendingConfirmation) -> (usize, bool) {
    (prompt.selection, prompt.ask_mode)
}

fn agent_shown(app: &App, tab: crate::model::chat::ChatTabId) -> bool {
    app.render
        .chat_panes
        .get(&tab)
        .is_some_and(|pane| pane.agent_view_area.is_some())
}

/// The transcript `tab`'s pane shows: the agent's, or the chat's own.
fn shown_transcript_mut(
    app: &mut App,
    tab: crate::model::chat::ChatTabId,
) -> Option<&mut crate::model::chat::ChatModel> {
    let agent_shown = agent_shown(app, tab);
    app.chat_workspace_mut()?
        .tab_mut(tab)
        .map(|tab| tab.chat.shown_transcript_mut(agent_shown))
}

/// How long after one Ctrl+C a second one leaves, as with Esc on a turn.
const LEAVE_ARMED: Duration = Duration::from_secs(2);

/// Ctrl+C with nothing selected: say that a second press leaves, or leave.
///
/// WHY two presses: Ctrl+C also copies a selection, and one pressed after
/// the selection was cleared must not close the TUI (T-507).
fn leave_on_second_press(app: &mut App) -> bool {
    let armed = app
        .chat
        .leave_armed_at
        .is_some_and(|at| at.elapsed() < LEAVE_ARMED);
    if armed {
        return true;
    }
    app.chat.leave_armed_at = Some(Instant::now());
    if let Some(chat) = app.chat_model_mut() {
        chat.notify_info(if !chat.agent_busy {
            "Press Ctrl+C again to leave koteli."
        } else if chat.turn_outlives_quit() || chat.remote_observation {
            "Press Ctrl+C again to leave koteli; the turn goes on. Esc twice stops it."
        } else {
            "Press Ctrl+C again to leave koteli, which stops this turn."
        });
    }
    false
}

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};

    let daemon_connected = app.connection.connected;
    // WHY this folder: a daemon serves one project, and this TUI connects by
    // itself to the one that serves its own (I-105 S1, S4).
    let how_to_connect = match app.connection.remote.as_deref() {
        None => "start `kotelid` in this folder, in another terminal".to_owned(),
        remote => koteli_protocol::daemon_advice(remote),
    };
    let refusal = (!daemon_connected)
        .then(|| app.connection.refusal_sentence())
        .flatten();

    if app.chat_model().is_none() {
        app.mode = Mode::TaskList;
        return false;
    }

    // WHY not from the shell pane: every key there but Ctrl+X is the shell's.
    if is_control_q_key(key) && !app.shell_input_active() {
        return true;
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
        return leave_on_second_press(app);
    }

    let focused_tab = app
        .chat_workspace()
        .map(|workspace| workspace.focused_tab_id());
    let input_width = focused_tab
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

    if let Some(before) = chat.pending_confirmation.as_ref().map(prompt_choice) {
        let quit = handle_confirmation_key(chat, key);
        let after = chat.pending_confirmation.as_ref().map(prompt_choice);
        // WHY here, not from a moment: the frame this key asks for must
        // already show the tint leaving the button it was on.
        if let (Some(tab), (from, false), Some((to, false))) = (focused_tab, before, after)
            && from != to
        {
            app.render
                .chat_panes
                .entry(tab)
                .or_default()
                .motion
                .choice_slide = Some((
                from,
                crate::app::Motion::new(crate::app::motion::CHOICE_SLIDE),
            ));
        }
        return quit;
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

    let agent_shown = app
        .chat_workspace()
        .is_some_and(|workspace| agent_shown(app, workspace.focused_tab_id()));
    // A compaction holds the tab's next turn as a running turn does.
    let compacting = app.focused_chat_is_compacting();
    let chat = match app.chat_model_mut() {
        Some(c) => c,
        None => return false,
    };
    let is_slash = chat.input.starts_with('/');
    let is_mention = chat.mention_picker_active();
    // A running command's input line hides the draft, so Esc leaves it.
    let draft_shown = chat.interactive_call_id.is_none();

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
        KeyCode::Esc if is_mention && draft_shown => {
            chat.dismiss_mention_picker();
            false
        }
        KeyCode::Esc if is_slash && draft_shown && chat.input.len() > 1 => {
            chat.input.truncate(1);
            chat.cursor = chat.cursor.min(1);
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc if is_slash && draft_shown => {
            chat.clear_input();
            chat.reset_slash_selection();
            false
        }
        // WHY before the interrupt: an open side panel is what Esc dismisses
        // first, as it does any overlay (I-094 S3); an answer still being
        // made there stops with it.
        KeyCode::Esc if chat.side_panel.is_some() => {
            app.close_side_panel();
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
                    if input.is_empty() {
                        return false;
                    }
                    // WHY into the running turn, not refused: the turn reads
                    // it at its next model call; where it cannot, the message
                    // waits for the turn to end and is sent then. A
                    // compaction holds the next turn, so it waits then too.
                    // Slash commands run now.
                    if (chat.agent_busy || compacting) && !is_slash {
                        if chat.queue_input() && !compacting {
                            app.steer_newest_queued();
                        }
                        return false;
                    }
                    let is_slash = input.starts_with('/');
                    if !is_slash && !daemon_connected {
                        // WHY the refusal when there is one: no reconnect
                        // helps a client its daemon refused (I-101 M3).
                        chat.notify_warn(match &refusal {
                            Some(refusal) => format!("{refusal} Draft kept."),
                            None => format!(
                                "{}: {}. Draft kept.",
                                koteli_protocol::NOT_CONNECTED,
                                how_to_connect
                            ),
                        });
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
                    } else {
                        // WHY: the message and its answer show in the
                        // transcript, not in an agent's view.
                        chat.view_agent(None);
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
            // WHY ahead of history: a queued message is newer than any sent
            // one. Never while a `bash` call takes the line: the draft is
            // hidden.
            if chat.interactive_call_id.is_none() && chat.pull_last_queued() {
                return false;
            }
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
            chat.shown_transcript_mut(agent_shown).page_up();
            false
        }
        // WHY Ctrl: a plain End is the composer's line end.
        KeyCode::End if key.modifiers == KeyModifiers::CONTROL => {
            chat.shown_transcript_mut(agent_shown).jump_to_latest();
            false
        }
        KeyCode::PageDown => {
            chat.shown_transcript_mut(agent_shown).page_down();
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

#[cfg(test)]
mod tests;
