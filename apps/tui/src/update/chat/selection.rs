//! Mouse selection and copy in the chat transcript (ADR-0011 decisions 5
//! and 6).

use std::time::{Duration, Instant};

use crossterm::event::{KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::app::{App, ChatPaneRenderState, SelectionEnd, TranscriptSelection};
use crate::model::chat::ChatTabId;

/// Presses this close together, on the same cell, count as a double or
/// triple click.
const MULTI_CLICK: Duration = Duration::from_millis(400);

/// The pane whose selection follows the pointer while the button is held.
pub(super) fn dragging_tab(app: &App) -> Option<ChatTabId> {
    app.render.chat_panes.iter().find_map(|(tab_id, pane)| {
        pane.selection
            .as_ref()
            .is_some_and(|selection| selection.dragging)
            .then_some(*tab_id)
    })
}

/// A left press on a code block's `copy` button in `tab`'s pane copies that
/// block. Returns whether the press was on one.
pub(super) fn on_copy_button(app: &mut App, tab: ChatTabId, ev: &MouseEvent) -> bool {
    let position = Position::new(ev.column, ev.row);
    let Some(code) = app
        .render
        .chat_panes
        .get(&tab)
        .and_then(|pane| crate::view::chat::copy_button_at(pane, position))
    else {
        return false;
    };
    app.copy_to_clipboard(tab, code);
    true
}

/// A left press in `tab`'s pane: starts, extends, or clears its selection.
/// Returns whether the press was on the transcript.
pub(super) fn on_press(app: &mut App, tab: ChatTabId, ev: &MouseEvent) -> bool {
    let position = Position::new(ev.column, ev.row);
    let Some(pane) = app.render.chat_panes.get_mut(&tab) else {
        return false;
    };
    if !pane.transcript.area.contains(position) {
        pane.selection = None;
        return false;
    }
    let Some(end) = crate::view::chat::transcript_end_at(pane, position) else {
        pane.selection = None;
        return true;
    };
    let now = Instant::now();
    let presses = match pane.last_press {
        Some((at, last, count)) if last == position && now.duration_since(at) <= MULTI_CLICK => {
            count % 3 + 1
        }
        _ => 1,
    };
    pane.last_press = Some((now, position, presses));

    if ev.modifiers.contains(KeyModifiers::SHIFT)
        && let Some(selection) = pane.selection.as_mut()
    {
        selection.head = end;
        selection.keys[1] = entry_key(&pane.entry_caches, end);
        selection.dragging = true;
        selection.extended = true;
        return true;
    }

    let (end, extended) = match presses {
        2 => (unit_around(pane, end, crate::render::word_at), true),
        3 => (unit_around(pane, end, crate::render::line_at), true),
        _ => (end, false),
    };
    let key = entry_key(&pane.entry_caches, end);
    pane.selection = Some(TranscriptSelection {
        anchor: end,
        head: end,
        dragging: true,
        extended,
        keys: [key, key],
    });
    true
}

/// A drag or release while `tab`'s selection is held.
pub(super) fn on_drag_or_release(app: &mut App, tab: ChatTabId, ev: &MouseEvent) {
    let position = Position::new(ev.column, ev.row);
    match ev.kind {
        MouseEventKind::Drag(MouseButton::Left) => {
            // On or past the top or bottom row the transcript scrolls a row a
            // move and the selection keeps growing into the new rows.
            // WHY: the transcript can start at the screen's top row, where
            // there is nothing above to drag into.
            let area = app
                .render
                .chat_panes
                .get(&tab)
                .map(|pane| pane.transcript.area)
                .unwrap_or_default();
            let scroll = super::shown_transcript_mut(app, tab).map(|chat| {
                if position.y <= area.y {
                    chat.auto_scroll = false;
                    chat.scroll = chat.scroll.saturating_sub(1);
                } else if position.y + 1 >= area.bottom() {
                    chat.scroll = (chat.scroll + 1).min(chat.max_scroll);
                    chat.auto_scroll = chat.scroll >= chat.max_scroll;
                }
                chat.scroll
            });
            let Some(pane) = app.render.chat_panes.get_mut(&tab) else {
                return;
            };
            if let Some(scroll) = scroll {
                pane.transcript.scroll = scroll;
            }
            let Some(end) = crate::view::chat::transcript_end_at(pane, position) else {
                return;
            };
            let key = entry_key(&pane.entry_caches, end);
            if let Some(selection) = pane.selection.as_mut()
                && selection.head != end
            {
                selection.head = end;
                selection.keys[1] = key;
                selection.extended = true;
            }
        }
        MouseEventKind::Up(MouseButton::Left) => {
            let Some(pane) = app.render.chat_panes.get_mut(&tab) else {
                return;
            };
            let Some(selection) = pane.selection.as_mut() else {
                return;
            };
            selection.dragging = false;
            if !selection.extended {
                // A click without a drag selects nothing.
                pane.selection = None;
                return;
            }
            if app.render.copy.on_select {
                copy_selection(app, tab);
            }
        }
        _ => {}
    }
}

/// `Ctrl+C` (or `Ctrl+Shift+C`) copies the focused pane's selection and
/// `Esc` clears it. `None` when the key is not for the selection.
pub(super) fn on_key(app: &mut App, key: &KeyEvent) -> Option<bool> {
    use crossterm::event::KeyCode;

    let tab = app.chat_workspace()?.focused_tab_id();
    app.render.chat_panes.get(&tab)?.selection.as_ref()?;
    if super::is_control_c_key(key) {
        copy_selection(app, tab);
        return Some(false);
    }
    if key.code == KeyCode::Esc {
        let chat = app.chat_model()?;
        // WHY: an open dialog or picker owns Esc; the selection waits.
        let overlay_open = chat.pending_confirmation.is_some()
            || chat.show_help
            || chat.show_session_picker
            || chat.show_agent_picker
            || chat.model_picker.is_some()
            || chat.show_theme_picker
            || chat.mention_picker_active()
            || chat.input.starts_with('/');
        if overlay_open {
            return None;
        }
        app.render.chat_panes.get_mut(&tab)?.selection = None;
        return Some(false);
    }
    None
}

/// Copy `tab`'s selection; the pane's notices say how.
pub(crate) fn copy_selection(app: &mut App, tab: ChatTabId) {
    let phase = app.render.thinking_wave_phase;
    let agent_shown = super::agent_shown(app, tab);
    let text = match (
        app.chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab(tab)),
        app.render.chat_panes.get_mut(&tab),
    ) {
        (Some(tab), Some(pane)) => {
            crate::view::chat::selection_text(tab.chat.shown_transcript(agent_shown), pane, phase)
        }
        _ => None,
    };
    if let Some(text) = text {
        app.copy_to_clipboard(tab, text);
    }
}

/// `end` widened to the unit `around` finds in its entry's projection.
fn unit_around(
    pane: &ChatPaneRenderState,
    end: SelectionEnd,
    around: fn(&str, usize) -> std::ops::Range<usize>,
) -> SelectionEnd {
    let Some(cache) = pane.entry_caches.get(end.start.block) else {
        return end;
    };
    let range = around(&cache.projection, end.start.offset);
    SelectionEnd {
        start: crate::render::Anchor {
            block: end.start.block,
            offset: range.start,
        },
        end: crate::render::Anchor {
            block: end.start.block,
            offset: range.end,
        },
    }
}

/// The render key of the entry an end is in, as last drawn.
fn entry_key(caches: &[crate::app::ChatEntryRenderCache], end: SelectionEnd) -> Option<u64> {
    caches.get(end.start.block).and_then(|cache| cache.key)
}

#[cfg(test)]
mod tests {
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use super::super::test_support::{test_app, test_root};
    use crate::app::App;
    use crate::model::chat::{ChatEntry, ChatEntryKind, ChatTabId};

    const ANSWER: &str = "Hello **world** and more text.\n\n```rust\nlet x = 1;\n```\n";

    fn app_with(name: &str, entries: Vec<ChatEntry>) -> (App, ChatTabId) {
        let mut app = test_app(&test_root(name));
        // WHY: the developer's own tui.toml must not change what a test sees.
        app.apply_tui_preferences(crate::app::TuiPreferences::default());
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let chat = &mut app.chat_workspace_mut().unwrap().tab_mut(tab).unwrap().chat;
        chat.entries = entries;
        chat.auto_scroll = true;
        (app, tab)
    }

    fn entry(kind: ChatEntryKind, text: &str) -> ChatEntry {
        ChatEntry {
            kind,
            text: text.into(),
            action: None,
        }
    }

    fn answer_app(name: &str) -> (App, ChatTabId) {
        app_with(
            name,
            vec![
                entry(ChatEntryKind::UserMessage, "first prompt"),
                entry(ChatEntryKind::AssistantToken, ANSWER),
            ],
        )
    }

    fn draw(terminal: &mut Terminal<TestBackend>, app: &mut App) -> Buffer {
        terminal
            .draw(|f| crate::view::draw(f, app))
            .unwrap()
            .buffer
            .clone()
    }

    /// The cell where `needle` (ASCII, one cell a byte) starts on screen.
    fn cell_of(buffer: &Buffer, needle: &str) -> (u16, u16) {
        let width = buffer.area.width;
        let len = needle.len() as u16;
        for y in 0..buffer.area.height {
            for x in 0..width.saturating_sub(len - 1) {
                if (0..len).all(|at| {
                    buffer[(x + at, y)].symbol() == &needle[usize::from(at)..usize::from(at) + 1]
                }) {
                    return (x, y);
                }
            }
        }
        panic!("{needle:?} not on screen")
    }

    fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) {
        super::super::on_mouse(
            app,
            &MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
        );
    }

    fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) {
        mouse(app, MouseEventKind::Down(MouseButton::Left), from);
        mouse(app, MouseEventKind::Drag(MouseButton::Left), to);
        mouse(app, MouseEventKind::Up(MouseButton::Left), to);
    }

    fn selected(app: &mut App, tab: ChatTabId) -> Option<String> {
        let phase = app.render.thinking_wave_phase;
        let chat = &app.chat.workspace.as_ref().unwrap().tab(tab).unwrap().chat;
        let pane = app.render.chat_panes.get_mut(&tab).unwrap();
        crate::view::chat::selection_text(chat, pane, phase)
    }

    /// The answer app, its chat showing an agent of its session that
    /// replied each of `replies`.
    fn agent_app(name: &str, replies: &[&str]) -> (App, ChatTabId) {
        use koteli_shared::event::AgentMessageRole;
        use koteli_shared::id::{AgentId, TaskId};

        let (mut app, tab) = answer_app(name);
        let session = uuid::Uuid::now_v7();
        let (task, worker) = (TaskId::new(), AgentId::new());
        let graph = &mut app.task.list.graph;
        graph.set_tasks(&[koteli_protocol::TaskSummary {
            id: format!("task-{task}"),
            description: "fix the parser".into(),
            state: "Running".into(),
            session: Some(session.to_string()),
            ..koteli_protocol::TaskSummary::default()
        }]);
        graph.add_node(worker, None, "code", &task.to_string());
        for reply in replies {
            graph.add_message(worker, AgentMessageRole::Assistant, reply);
        }
        let chat = &mut app.chat_workspace_mut().unwrap().tab_mut(tab).unwrap().chat;
        chat.bind_conversation(Some(session));
        chat.view_agent(Some(&worker.to_string()));
        // The startup notice would cover the agent's rows.
        chat.notifications.clear();
        (app, tab)
    }

    fn agent_scroll(app: &App, tab: ChatTabId) -> usize {
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        chat.viewed_agent.as_ref().unwrap().transcript.scroll
    }

    #[test]
    fn dragging_past_the_top_edge_of_a_shown_agent_scrolls_the_agent() {
        let replies: Vec<String> = (0..40).map(|index| format!("agent line {index}")).collect();
        let replies: Vec<&str> = replies.iter().map(String::as_str).collect();
        let (mut app, tab) = agent_app("selection-agent-edge", &replies);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let scroll = agent_scroll(&app, tab);
        let chat_scroll = app.chat_workspace().unwrap().tab(tab).unwrap().chat.scroll;
        assert!(scroll > 0);
        let area = app.render.chat_panes[&tab].transcript.area;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            cell_of(&buffer, "agent line 39"),
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            (area.x, area.y),
        );
        assert_eq!(agent_scroll(&app, tab), scroll - 1);
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        assert_eq!(chat.scroll, chat_scroll, "the chat's stays");
    }

    #[test]
    fn a_drag_over_a_shown_agent_copies_the_agents_text() {
        let (mut app, _) = agent_app("selection-agent-copy", &["The agent says **hello** there."]);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let from = cell_of(&buffer, "agent says");
        let (x, y) = cell_of(&buffer, "there");
        drag(&mut app, from, (x + 4, y));

        let expected = "agent says hello there";
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52(expected).unwrap()]
        );
    }

    #[test]
    fn a_drag_into_a_code_surface_copies_the_shown_text_over_osc52() {
        let (mut app, tab) = answer_app("selection-drag-copy");
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let from = cell_of(&buffer, "world");
        let (x, y) = cell_of(&buffer, "= 1");
        drag(&mut app, from, (x + 2, y));

        let expected = "world and more text.\nlet x = 1";
        assert_eq!(selected(&mut app, tab).as_deref(), Some(expected));
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52(expected).unwrap()]
        );
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("OSC 52")),
            "the notice names the path"
        );

        // The selection is painted over exactly its cells.
        let buffer = draw(&mut terminal, &mut app);
        let selection = crate::theme::theme().selection;
        assert_eq!(buffer[from].bg, selection);
        assert_eq!(buffer[(x + 2, y)].bg, selection);
        assert_ne!(buffer[(x + 3, y)].bg, selection, "the `;` is not selected");
        let (hello, row) = cell_of(&buffer, "Hello");
        assert_ne!(buffer[(hello, row)].bg, selection);
    }

    #[test]
    fn a_per_code_point_terminal_shows_one_cell_emoji_and_copies_the_source() {
        use crate::render::{TerminalWidthProfile, set_active_profile};

        set_active_profile(TerminalWidthProfile::PerCodePoint);
        let (mut app, tab) = app_with(
            "selection-per-code-point",
            vec![
                entry(ChatEntryKind::UserMessage, "first prompt"),
                entry(
                    ChatEntryKind::AssistantToken,
                    "go \u{25B6}\u{FE0F} next end\n",
                ),
            ],
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let (x, y) = cell_of(&buffer, "go");
        assert_eq!(
            buffer[(x + 3, y)].symbol(),
            "\u{25B6}",
            "drawn without VS16"
        );
        assert_eq!(
            cell_of(&buffer, "next"),
            (x + 5, y),
            "the arrow takes one cell"
        );

        drag(&mut app, (x, y), (x + 8, y));
        assert_eq!(
            selected(&mut app, tab).as_deref(),
            Some("go \u{25B6}\u{FE0F} next")
        );
        set_active_profile(TerminalWidthProfile::PerCluster);
    }

    #[test]
    fn a_click_without_a_drag_selects_and_copies_nothing() {
        let (mut app, tab) = answer_app("selection-plain-click");
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let at = cell_of(&buffer, "world");
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), at);
        assert!(app.render.chat_panes[&tab].selection.is_none());
        assert!(app.render.terminal_writes.is_empty());
    }

    #[test]
    fn double_and_triple_clicks_select_a_word_and_a_line() {
        let (mut app, tab) = answer_app("selection-multi-click");
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let (x, y) = cell_of(&buffer, "world");
        let at = (x + 1, y);
        for _ in 0..2 {
            mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
            mouse(&mut app, MouseEventKind::Up(MouseButton::Left), at);
        }
        assert_eq!(selected(&mut app, tab).as_deref(), Some("world"));
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), at);
        assert_eq!(
            selected(&mut app, tab).as_deref(),
            Some("Hello world and more text.")
        );
    }

    #[test]
    fn shift_click_extends_and_keys_copy_or_clear() {
        let (mut app, tab) = answer_app("selection-keys");
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);

        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(!super::super::on_key(&mut app, &ctrl_c));
        assert!(app.render.terminal_writes.is_empty(), "nothing to copy");

        drag(&mut app, cell_of(&buffer, "Hello"), cell_of(&buffer, "llo"));
        let (x, y) = cell_of(&buffer, "more");
        super::super::on_mouse(
            &mut app,
            &MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: x + 3,
                row: y,
                modifiers: KeyModifiers::SHIFT,
            },
        );
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (x + 3, y));
        let extended = "Hello world and more";
        assert_eq!(selected(&mut app, tab).as_deref(), Some(extended));

        app.render.terminal_writes.clear();
        assert!(!super::super::on_key(&mut app, &ctrl_c));
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52(extended).unwrap()]
        );

        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!super::super::on_key(&mut app, &esc));
        assert!(app.render.chat_panes[&tab].selection.is_none());
    }

    #[test]
    fn a_selection_survives_scrolling_and_streaming_and_clears_with_its_entry() {
        let mut entries = vec![entry(ChatEntryKind::UserMessage, "first prompt")];
        entries.push(entry(ChatEntryKind::AssistantToken, ANSWER));
        entries.extend(
            (0..30).map(|index| entry(ChatEntryKind::AssistantToken, &format!("filler {index}"))),
        );
        let (mut app, tab) = app_with("selection-survives", entries);
        app.chat_workspace_mut()
            .unwrap()
            .tab_mut(tab)
            .unwrap()
            .chat
            .auto_scroll = false;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        drag(
            &mut app,
            cell_of(&buffer, "world"),
            cell_of(&buffer, "and more"),
        );
        assert_eq!(selected(&mut app, tab).as_deref(), Some("world a"));

        // Scrolled out of view and streamed into, it still copies the same.
        {
            let chat = &mut app.chat_workspace_mut().unwrap().tab_mut(tab).unwrap().chat;
            chat.scroll = chat.max_scroll;
            chat.entries.last_mut().unwrap().text.push_str(" more");
        }
        draw(&mut terminal, &mut app);
        assert_eq!(selected(&mut app, tab).as_deref(), Some("world a"));

        app.chat_workspace_mut()
            .unwrap()
            .tab_mut(tab)
            .unwrap()
            .chat
            .entries
            .truncate(1);
        draw(&mut terminal, &mut app);
        assert!(app.render.chat_panes[&tab].selection.is_none());
    }

    #[test]
    fn dragging_past_the_top_edge_scrolls_and_keeps_selecting() {
        let entries = (0..40)
            .map(|index| entry(ChatEntryKind::AssistantToken, &format!("line {index}")))
            .collect();
        let (mut app, tab) = app_with("selection-edge-scroll", entries);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let scroll = app.chat_workspace().unwrap().tab(tab).unwrap().chat.scroll;
        assert!(scroll > 0);
        let area = app.render.chat_panes[&tab].transcript.area;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            cell_of(&buffer, "line 39"),
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            (area.x, 0),
        );
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        assert_eq!(chat.scroll, scroll - 1);
        assert!(!chat.auto_scroll);
        let selection = app.render.chat_panes[&tab].selection.clone().unwrap();
        assert!(selection.dragging);
        assert!(selection.head.start < selection.anchor.start);
    }

    #[test]
    fn a_click_on_a_thought_heading_toggles_it_instead_of_selecting() {
        let thought = ChatEntry {
            kind: ChatEntryKind::Thought {
                duration: Some(std::time::Duration::from_secs(2)),
                expanded: false,
            },
            text: "pondering".into(),
            action: None,
        };
        let (mut app, tab) = app_with("selection-toggle", vec![thought]);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        let toggle = app.render.chat_panes[&tab].detail_toggle_areas[0].area;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (toggle.x + 2, toggle.y),
        );
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        assert!(matches!(
            chat.entries[0].kind,
            ChatEntryKind::Thought { expanded: true, .. }
        ));
        assert!(app.render.chat_panes[&tab].selection.is_none());
    }

    #[test]
    fn slash_copy_copies_the_last_answer_source() {
        let (mut app, tab) = app_with(
            "selection-slash-copy",
            vec![
                entry(ChatEntryKind::AssistantToken, ANSWER),
                entry(ChatEntryKind::UserMessage, "thanks"),
            ],
        );
        assert!(!super::super::handle_slash_command(&mut app, "/copy"));
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52(ANSWER).unwrap()],
            "the markdown source, not the rendered text"
        );

        let (mut app, tab_without) = app_with("selection-slash-copy-none", vec![]);
        assert!(!super::super::handle_slash_command(&mut app, "/copy"));
        assert!(app.render.terminal_writes.is_empty());
        let chat = &app.chat_workspace().unwrap().tab(tab_without).unwrap().chat;
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("No answer"))
        );
        let _ = tab;
    }

    #[test]
    fn scroll_mode_selects_nothing_and_copy_on_select_can_be_off() {
        let (mut app, tab) = answer_app("selection-modes");
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        let (from, to) = (cell_of(&buffer, "world"), cell_of(&buffer, "more"));

        let mut preferences = app.tui_preferences();
        preferences.mouse.mode = crate::app::MouseMode::Scroll;
        app.apply_tui_preferences(preferences);
        drag(&mut app, from, to);
        assert!(app.render.chat_panes[&tab].selection.is_none());

        preferences.mouse.mode = crate::app::MouseMode::Full;
        preferences.copy.on_select = false;
        app.apply_tui_preferences(preferences);
        drag(&mut app, from, to);
        assert!(app.render.chat_panes[&tab].selection.is_some());
        assert!(
            app.render.terminal_writes.is_empty(),
            "release does not copy"
        );
        assert_eq!(selected(&mut app, tab).as_deref(), Some("world and m"));
    }

    #[test]
    fn a_click_on_a_code_header_copy_button_copies_that_code() {
        use crate::model::chat::ToolActionState;

        let read = ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: r#"[read_file] {"path":"src/a.rs","offset":7}"#.into(),
            action: Some(ToolActionState::Finished {
                duration: None,
                succeeded: true,
                output: "fn a() {}\nfn b() {}".into(),
                expanded: true,
            }),
        };
        let (mut app, tab) = app_with(
            "selection-copy-button",
            vec![entry(ChatEntryKind::AssistantToken, ANSWER), read],
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        let buffer = draw(&mut terminal, &mut app);

        // The first `copy` is the answer's code block, the second read_file's.
        let first = cell_of(&buffer, "copy");
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), first);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), first);
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52("let x = 1;").unwrap()]
        );
        assert!(
            app.render.chat_panes[&tab].selection.is_none(),
            "no selection"
        );

        app.render.terminal_writes.clear();
        let (x, y) = first;
        let mut second = None;
        for row in y + 1..buffer.area.height {
            let line: String = (0..buffer.area.width)
                .map(|x| buffer[(x, row)].symbol())
                .collect();
            if let Some(at) = line.find("copy") {
                assert!(line[..at].is_ascii());
                second = Some((at as u16, row));
                break;
            }
        }
        let second = second.expect("read_file's header has a copy button");
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), second);
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52("fn a() {}\nfn b() {}").unwrap()],
            "the code without its line numbers"
        );

        // Hovering the button lifts it.
        mouse(&mut app, MouseEventKind::Moved, (x + 1, y));
        let buffer = draw(&mut terminal, &mut app);
        let lifted = crate::theme::hover_bg(crate::theme::theme().code_bg);
        assert!((x..x + 4).all(|column| buffer[(column, y)].bg == lifted));
        assert_ne!(buffer[(x - 2, y)].bg, lifted);
    }
}
