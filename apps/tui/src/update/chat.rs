use std::time::{Duration, Instant};

use crate::app::App;
use crate::model::chat::{AgentType, ChatEntry, ChatEntryKind, SLASH_COMMANDS};
use crate::model::Mode;

fn handle_slash_command(app: &mut App, input: &str) -> bool {
    // Extract App fields needed by specific commands before borrowing chat
    let token_usage = app.token_usage;
    let max_tokens = app.max_tokens;
    let current_dir = app.current_dir.clone();

    let chat = app.chat_model.as_mut().unwrap();
    match input {
        "/help" => {
            chat.show_help = true;
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/clear" => {
            chat.entries.clear();
            chat.messages.clear();
            chat.input.clear();
            chat.cursor = 0;
            chat.last_separator_date = None;
            chat.last_separator_text = None;
            false
        }
        "/exit" | "/quit" => {
            app.mode = Mode::TaskList;
            false
        }
        "/retry" => {
            chat.retry_last_input();
            false
        }
        "/compact" => {
            chat.compact();
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/cost" => {
            let pct = if max_tokens > 0 {
                token_usage as f64 / max_tokens as f64 * 100.0
            } else {
                0.0
            };
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::System,
                text: format!(
                    "Token usage: {token_usage} / {max_tokens} ({pct:.1}%)"
                ),
                rendered: String::new(),
                cached_lines: Vec::new(),
                cached_width: 0,
            });
            chat.scroll_to_end();
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/model" => {
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::System,
                text: format!("Project: {current_dir}"),
                rendered: String::new(),
                cached_lines: Vec::new(),
                cached_width: 0,
            });
            chat.scroll_to_end();
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        "/agent" => {
            chat.show_agent_picker = true;
            chat.agent_picker_selection = 0;
            chat.input.clear();
            chat.cursor = 0;
            false
        }
        _ => {
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::System,
                text: format!("Unknown command: {input}. Try /help."),
                rendered: String::new(),
                cached_lines: Vec::new(),
                cached_width: 0,
            });
            chat.scroll_to_end();
            chat.input.clear();
            chat.cursor = 0;
            false
        }
    }
}

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;

    // Handle agent picker Enter before borrowing chat
    if key.code == KeyCode::Enter {
        let selection = app.chat_model.as_ref().and_then(|c| {
            if c.show_agent_picker { Some(c.agent_picker_selection) } else { None }
        });
        if let Some(idx) = selection {
            let agents = AgentType::list();
            if let Some(&agent) = agents.get(idx) {
                app.switch_active_agent(agent);
            }
            if let Some(chat) = app.chat_model.as_mut() {
                chat.show_agent_picker = false;
            }
            return false;
        }
    }

    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => {
            app.mode = Mode::TaskList;
            return false;
        }
    };

    let is_slash = chat.input.starts_with('/');

    // Detect paste: if Enter arrives within 50ms of the previous key event,
    // it's part of a paste — insert newline instead of sending.
    let now = Instant::now();
    let rapid_arrival = match chat.last_key_time {
        Some(t) => now.saturating_duration_since(t) < Duration::from_millis(50),
        None => false,
    };
    chat.last_key_time = Some(now);

    let agents = AgentType::list();

    match key.code {
        KeyCode::Esc if chat.show_agent_picker => {
            chat.show_agent_picker = false;
            false
        }
        KeyCode::Up if chat.show_agent_picker => {
            let len = agents.len();
            chat.agent_picker_selection = (chat.agent_picker_selection + len - 1) % len;
            false
        }
        KeyCode::Down if chat.show_agent_picker => {
            let len = agents.len();
            chat.agent_picker_selection = (chat.agent_picker_selection + 1) % len;
            false
        }
        KeyCode::F(1) => {
            chat.show_help = !chat.show_help;
            false
        }
        KeyCode::Esc if chat.show_help => {
            chat.show_help = false;
            false
        }
        KeyCode::Esc if chat.agent_busy && chat.is_interrupt_armed() => {
            chat.interrupt();
            false
        }
        KeyCode::Esc if chat.agent_busy => {
            chat.arm_interrupt();
            false
        }
        KeyCode::Esc if is_slash && chat.input.len() > 1 => {
            chat.input.truncate(1);
            chat.cursor = chat.cursor.min(1);
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc if is_slash => {
            chat.input.clear();
            chat.cursor = 0;
            chat.reset_slash_selection();
            false
        }
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            use crossterm::event::KeyModifiers;
            if key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL) {
                chat.insert_at_cursor('\n');
                false
            } else if rapid_arrival {
                chat.insert_at_cursor('\n');
                if is_slash { chat.reset_slash_selection(); }
                false
            } else {
                // Extract input and clear chat, then drop borrow
                let (input_text, is_slash_cmd) = {
                    let input = chat.input.trim().to_string();
                    if input.is_empty() || chat.agent_busy {
                        return false;
                    }
                    let is_slash = input.starts_with('/');
                    chat.input.clear();
                    chat.cursor = 0;
                    if is_slash {
                        chat.reset_slash_selection();
                    }
                    (input, is_slash)
                };
                // chat borrow is dropped — can re-borrow app
                if is_slash_cmd {
                    handle_slash_command(app, &input_text)
                } else if let Some(c) = app.chat_model.as_mut() {
                    c.send(input_text);
                    false
                } else {
                    false
                }
            }
        }
        KeyCode::Backspace => {
            chat.delete_before_cursor();
            if is_slash { chat.reset_slash_selection(); }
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
        KeyCode::Up if is_slash => {
            chat.slash_selection_up(chat.slash_cmd_count());
            false
        }
        KeyCode::Up => {
            if chat.input.is_empty() {
                chat.scroll_up();
            } else {
                let prev = chat.cursor;
                chat.cursor_up();
                if chat.cursor == prev {
                    if chat.cursor == 0 {
                        chat.history_up();
                    } else {
                        chat.cursor = 0;
                    }
                }
            }
            false
        }
        KeyCode::Down if is_slash => {
            chat.slash_selection_down(chat.slash_cmd_count());
            false
        }
        KeyCode::Down => {
            if chat.input.is_empty() {
                chat.scroll_down();
            } else {
                let prev = chat.cursor;
                chat.cursor_down();
                if chat.cursor == prev {
                    if chat.cursor == chat.input.len() {
                        chat.history_down();
                    } else {
                        chat.cursor = chat.input.len();
                    }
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
        KeyCode::Tab if is_slash => {
            let trimmed = chat.input.trim().to_string();
            let matching: Vec<&&str> = SLASH_COMMANDS.iter().filter(|c| c.starts_with(&trimmed)).collect();
            let display: Vec<&&str> = if matching.is_empty() && trimmed.len() > 1 {
                SLASH_COMMANDS.iter().collect()
            } else {
                matching
            };
            let count = display.len();
            if count > 0 {
                let sel = chat.slash_selection.min(count.saturating_sub(1));
                chat.complete_to_selected(display[sel]);
            }
            false
        }
        KeyCode::Char(c) => {
            chat.insert_at_cursor(c);
            if is_slash { chat.reset_slash_selection(); }
            false
        }
        _ => false,
    }
}

pub fn on_mouse(app: &mut App, ev: &crossterm::event::MouseEvent) {
    use crossterm::event::MouseEventKind;
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return,
    };
    let pos = ratatui::layout::Position::new(ev.column.into(), ev.row.into());
    if matches!(ev.kind, MouseEventKind::Down(_)) && chat.show_help && chat.help_area.contains(pos) {
        chat.show_help = false;
        return;
    }
    if matches!(ev.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_))
        && chat.scrollbar_area.contains(pos) && chat.max_scroll > 0
    {
        let row = ev.row.saturating_sub(chat.scrollbar_area.y) as usize;
        let track_h = chat.scrollbar_area.height as usize;
        let new_scroll = row * chat.max_scroll / track_h;
        chat.scroll = new_scroll.min(chat.max_scroll);
        chat.auto_scroll = chat.scroll >= chat.max_scroll;
        return;
    }
    match ev.kind {
        MouseEventKind::ScrollUp => {
            chat.scroll_up();
        }
        MouseEventKind::ScrollDown => {
            chat.scroll_down();
        }
        _ => {}
    }
}
