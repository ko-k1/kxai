//! Transcript search keys (ADR-0011 decision 7): `Ctrl+F` opens the bar in
//! the focused pane; while it is open, keys edit the query and move between
//! matches. The view finds the matches and scrolls to the current one.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Motion, TranscriptSearch, motion};

/// Handle `key` for the focused pane's search. `None` lets the key through:
/// no bar is open, or the key keeps its usual meaning (`PageUp`,
/// `PageDown`, `Ctrl+C`, workspace keys).
pub(super) fn on_key(app: &mut App, key: &KeyEvent) -> Option<bool> {
    let tab = app.chat_workspace()?.focused_tab_id();
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    if control && matches!(key.code, KeyCode::Char('f' | 'F')) {
        let chat = app.chat_model()?;
        // WHY: an open dialog or picker owns the keyboard; a transcript
        // with no entries has nothing to search.
        let blocked = chat.pending_confirmation.is_some()
            || chat.show_help
            || chat.show_session_picker
            || chat.show_agent_picker
            || chat.model_picker.is_some()
            || chat.show_theme_picker
            || chat.entries.is_empty();
        if blocked {
            return None;
        }
        open(app, tab);
        return Some(false);
    }

    let pane = app.render.chat_panes.get_mut(&tab)?;
    // A parked search leaves the keys to transcript mode.
    let search = pane.search.as_mut().filter(|search| !search.parked)?;
    match key.code {
        KeyCode::PageUp | KeyCode::PageDown => return None,
        // Jump to latest; a plain End is the query's end.
        KeyCode::End if control => return None,
        _ if super::is_control_c_key(key) => return None,
        // In transcript mode the matches stay for `n`/`N`.
        KeyCode::Esc if pane.transcript_mode.is_some() => search.parked = true,
        KeyCode::Esc => pane.search = None,
        KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => step(search, false),
        KeyCode::Enter | KeyCode::Down => step(search, true),
        KeyCode::Up => step(search, false),
        KeyCode::Left => search.cursor = previous_boundary(&search.query, search.cursor),
        KeyCode::Right => search.cursor = next_boundary(&search.query, search.cursor),
        KeyCode::Home => search.cursor = 0,
        KeyCode::End => search.cursor = search.query.len(),
        KeyCode::Backspace => {
            let start = previous_boundary(&search.query, search.cursor);
            search.query.replace_range(start..search.cursor, "");
            search.cursor = start;
        }
        KeyCode::Delete => {
            let end = next_boundary(&search.query, search.cursor);
            search.query.replace_range(search.cursor..end, "");
        }
        KeyCode::Char(c) if !control && !key.modifiers.contains(KeyModifiers::ALT) => {
            search.query.insert(search.cursor, c);
            search.cursor += c.len_utf8();
        }
        // Other keys would reach the hidden composer; the bar keeps them.
        _ => {}
    }
    Some(false)
}

/// Open `tab`'s search bar, or bring back a parked one with its query. A
/// bar that was not showing plays its intro.
pub(super) fn open(app: &mut App, tab: crate::model::chat::ChatTabId) {
    let pane = app.render.chat_panes.entry(tab).or_default();
    let showing = pane.search.as_ref().is_some_and(|search| !search.parked);
    pane.search
        .get_or_insert_with(TranscriptSearch::default)
        .parked = false;
    if !showing {
        pane.motion.bar_intro = Some(Motion::new(motion::BAR_INTRO));
    }
}

/// Make the next (or previous) match current, wrapping at both ends.
pub(super) fn step(search: &mut TranscriptSearch, forward: bool) {
    let count = search.matches.len();
    if count == 0 {
        return;
    }
    search.current = Some(match (search.current, forward) {
        (Some(current), true) => (current + 1) % count,
        (Some(current), false) => (current + count - 1) % count,
        (None, true) => 0,
        (None, false) => count - 1,
    });
    search.reveal = true;
}

fn previous_boundary(text: &str, at: usize) -> usize {
    text[..at]
        .char_indices()
        .next_back()
        .map_or(0, |(at, _)| at)
}

fn next_boundary(text: &str, at: usize) -> usize {
    text[at..].chars().next().map_or(at, |c| at + c.len_utf8())
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use super::super::test_support::{test_app, test_root};
    use crate::app::App;
    use crate::model::chat::{ChatEntry, ChatEntryKind, ChatModel, ChatTabId, ToolActionState};
    use crate::theme::theme;

    fn app_with(name: &str, entries: Vec<ChatEntry>) -> (App, ChatTabId) {
        let mut app = test_app(&test_root(name));
        // WHY: the developer's own tui.toml must not change what a test sees.
        app.apply_tui_preferences(crate::app::TuiPreferences::default());
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let chat = chat_mut(&mut app, tab);
        chat.entries = entries;
        chat.auto_scroll = true;
        (app, tab)
    }

    fn chat_mut(app: &mut App, tab: ChatTabId) -> &mut ChatModel {
        &mut app.chat_workspace_mut().unwrap().tab_mut(tab).unwrap().chat
    }

    fn entry(kind: ChatEntryKind, text: &str) -> ChatEntry {
        ChatEntry {
            kind,
            text: text.into(),
            action: None,
        }
    }

    fn collapsed_tool(output: &str) -> ChatEntry {
        ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: r#"[read_file] {"path":"src/lib.rs"}"#.into(),
            action: Some(ToolActionState::Finished {
                duration: None,
                succeeded: true,
                output: output.into(),
                expanded: false,
            }),
        }
    }

    fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        super::super::on_key(app, &KeyEvent::new(code, modifiers));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            key(app, KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    fn open(app: &mut App) {
        key(app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    }

    fn draw(terminal: &mut Terminal<TestBackend>, app: &mut App) -> Buffer {
        terminal
            .draw(|f| crate::view::draw(f, app))
            .unwrap()
            .buffer
            .clone()
    }

    fn row_text(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    fn screen(buffer: &Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| row_text(buffer, y))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Cells where `needle` (ASCII) starts on screen, top to bottom.
    fn cells_of(buffer: &Buffer, needle: &str) -> Vec<(u16, u16)> {
        let mut found = Vec::new();
        for y in 0..buffer.area.height {
            let row = row_text(buffer, y);
            let mut from = 0;
            while let Some(at) = row[from..].find(needle) {
                found.push(((from + at) as u16, y));
                from += at + needle.len();
            }
        }
        found
    }

    fn search(app: &App, tab: ChatTabId) -> Option<&crate::app::TranscriptSearch> {
        app.render.chat_panes.get(&tab)?.search.as_ref()
    }

    fn three_needles() -> Vec<ChatEntry> {
        vec![
            entry(ChatEntryKind::UserMessage, "where is the needle"),
            entry(
                ChatEntryKind::AssistantToken,
                "One needle here.\n\nAnd a needle there.",
            ),
        ]
    }

    #[test]
    fn ctrl_f_swaps_the_composer_for_the_bar_and_esc_brings_the_draft_back() {
        let (mut app, tab) = app_with("search-open-close", three_needles());
        chat_mut(&mut app, tab).input = "my draft".into();
        chat_mut(&mut app, tab).cursor = 3;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        open(&mut app);
        type_text(&mut app, "needle");
        let buffer = draw(&mut terminal, &mut app);
        let text = screen(&buffer);
        assert!(text.contains(" Find "), "{text}");
        assert!(text.contains("1/3"), "{text}");
        assert!(!text.contains("my draft"), "{text}");
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        assert_eq!((chat.input.as_str(), chat.cursor), ("my draft", 3));

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(search(&app, tab).is_none());
        let text = screen(&draw(&mut terminal, &mut app));
        assert!(text.contains("my draft"), "{text}");
        assert!(!text.contains(" Find "), "{text}");
    }

    #[test]
    fn enter_and_arrows_step_through_matches_and_wrap() {
        let (mut app, tab) = app_with("search-step", three_needles());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        open(&mut app);
        type_text(&mut app, "needle");
        draw(&mut terminal, &mut app);
        let current = |app: &App| search(app, tab).unwrap().current;
        assert_eq!(current(&app), Some(0));

        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(current(&app), Some(1));
        key(&mut app, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(current(&app), Some(2));
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(current(&app), Some(0));
        key(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(current(&app), Some(2));
        key(&mut app, KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(current(&app), Some(1));
        let text = screen(&draw(&mut terminal, &mut app));
        assert!(text.contains("2/3"), "{text}");
    }

    #[test]
    fn visible_matches_are_highlighted_and_the_current_one_differs() {
        let (mut app, tab) = app_with("search-highlight", three_needles());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        open(&mut app);
        type_text(&mut app, "needle");
        draw(&mut terminal, &mut app);
        // The settled highlight, once the match's landing pulse ends.
        settle(&mut app, tab);
        let buffer = draw(&mut terminal, &mut app);

        // The bar (bottom rows) shows the query too; only transcript rows count.
        let cells: Vec<_> = cells_of(&buffer, "needle")
            .into_iter()
            .filter(|&(_, y)| y < 19)
            .collect();
        assert_eq!(cells.len(), 3, "{:?}\n{}", cells, screen(&buffer));
        let background = |(x, y): (u16, u16)| buffer[(x, y)].bg;
        assert_eq!(background(cells[0]), theme().search_current);
        assert_eq!(
            background((cells[0].0 + 5, cells[0].1)),
            theme().search_current
        );
        assert_eq!(background(cells[1]), theme().search_match);
        assert_eq!(background(cells[2]), theme().search_match);
        assert_ne!(
            background((cells[1].0 + 6, cells[1].1)),
            theme().search_match
        );
    }

    #[test]
    fn a_match_in_a_collapsed_tool_far_above_expands_it_and_scrolls_to_it() {
        let mut entries = vec![collapsed_tool("fn zebra() {}\n")];
        for index in 0..40 {
            entries.push(entry(
                ChatEntryKind::UserMessage,
                &format!("filler prompt {index}"),
            ));
        }
        let (mut app, tab) = app_with("search-reveal", entries);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let text = screen(&draw(&mut terminal, &mut app));
        assert!(!text.contains("zebra"), "{text}");

        open(&mut app);
        type_text(&mut app, "zebra");
        draw(&mut terminal, &mut app);
        // The settled highlight, once the match's landing pulse ends.
        settle(&mut app, tab);
        let buffer = draw(&mut terminal, &mut app);
        let text = screen(&buffer);
        assert!(text.contains("fn zebra()"), "{text}");
        assert!(text.contains("1/1"), "{text}");
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        assert!(matches!(
            chat.entries[0].action,
            Some(ToolActionState::Finished { expanded: true, .. })
        ));
        assert!(!chat.auto_scroll);
        let cell = cells_of(&buffer, "zebra")
            .into_iter()
            .find(|&(_, y)| y < 20)
            .expect("zebra in the transcript");
        assert_eq!(buffer[cell].bg, theme().search_current);
    }

    #[test]
    fn revealing_a_match_lays_out_the_rows_below_its_estimated_answer() {
        // WHY: one paragraph of short source lines is estimated a row per
        // line but renders as one wrapped row, so laying the revealed answer
        // out moves every row below it.
        let answer = (0..12)
            .map(|index| format!("word{index}"))
            .chain(["zebra".to_owned()])
            .collect::<Vec<_>>()
            .join("\n");
        let mut entries = vec![entry(ChatEntryKind::AssistantToken, &answer)];
        for index in 0..40 {
            entries.push(entry(
                ChatEntryKind::UserMessage,
                &format!("filler prompt {index}"),
            ));
        }
        let (mut app, tab) = app_with("search-reveal-rows", entries);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        let pane = &app.render.chat_panes[&tab];
        let estimated = pane.transcript.entry_starts[1] - pane.transcript.entry_starts[0];

        open(&mut app);
        type_text(&mut app, "zebra");
        draw(&mut terminal, &mut app);
        let pane = &app.render.chat_panes[&tab];
        let laid_out = pane.entry_caches[0].lines.len();
        assert_ne!(
            laid_out, estimated,
            "the estimate must be off for this check"
        );
        let starts = &pane.transcript.entry_starts;
        assert_eq!(starts[1] - starts[0], laid_out);
        let rows: usize = pane
            .entry_caches
            .iter()
            .map(|cache| cache.lines.len())
            .sum();
        assert_eq!(starts.last().copied(), Some(rows));
    }

    #[test]
    fn a_wide_grapheme_match_highlights_both_of_its_cells() {
        let (mut app, tab) = app_with(
            "search-wide",
            vec![entry(ChatEntryKind::AssistantToken, "前置き 日本語 after")],
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        open(&mut app);
        type_text(&mut app, "日本");
        draw(&mut terminal, &mut app);
        // The settled highlight, once the match's landing pulse ends.
        settle(&mut app, tab);
        let buffer = draw(&mut terminal, &mut app);
        let (x, y) = (0..19)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .find(|&cell| buffer[cell].symbol() == "日")
            .expect("日 on screen");
        for column in x..x + 4 {
            assert_eq!(
                buffer[(column, y)].bg,
                theme().search_current,
                "column {column}"
            );
        }
        assert_ne!(buffer[(x + 4, y)].bg, theme().search_current);
        assert_ne!(buffer[(x - 1, y)].bg, theme().search_current);
    }

    #[test]
    fn no_matches_says_so_and_enter_does_nothing() {
        let (mut app, tab) = app_with("search-none", three_needles());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        open(&mut app);
        type_text(&mut app, "absent");
        let text = screen(&draw(&mut terminal, &mut app));
        assert!(text.contains("no matches"), "{text}");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(search(&app, tab).unwrap().current, None);
        let chat = &app.chat_workspace().unwrap().tab(tab).unwrap().chat;
        assert!(chat.input.is_empty());
    }

    #[test]
    fn query_editing_moves_by_characters() {
        let (mut app, tab) = app_with("search-edit", three_needles());
        open(&mut app);
        type_text(&mut app, "néedle");
        key(&mut app, KeyCode::Left, KeyModifiers::NONE);
        key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
        key(&mut app, KeyCode::Home, KeyModifiers::NONE);
        key(&mut app, KeyCode::Delete, KeyModifiers::NONE);
        let search = search(&app, tab).unwrap();
        assert_eq!(search.query, "éede");
        assert_eq!(search.cursor, 0);
    }

    #[test]
    fn an_empty_transcript_does_not_open_the_bar() {
        let (mut app, tab) = app_with("search-empty", Vec::new());
        open(&mut app);
        assert!(search(&app, tab).is_none());
    }

    #[test]
    fn page_keys_still_scroll_while_the_bar_is_open() {
        let entries = (0..40)
            .map(|index| entry(ChatEntryKind::UserMessage, &format!("prompt {index}")))
            .collect();
        let (mut app, tab) = app_with("search-page", entries);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        open(&mut app);
        let before = chat_mut(&mut app, tab).scroll;
        key(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        assert!(chat_mut(&mut app, tab).scroll < before);
        assert!(search(&app, tab).is_some());
    }

    fn motion(app: &App, tab: ChatTabId) -> crate::app::PaneMotion {
        app.render.chat_panes[&tab].motion.clone()
    }

    /// Run every motion of `tab`'s pane to its end.
    fn settle(app: &mut App, tab: ChatTabId) {
        app.render.chat_panes.get_mut(&tab).unwrap().motion.finish();
    }

    #[test]
    fn opening_the_bar_plays_its_intro_and_pressing_ctrl_f_again_does_not() {
        let (mut app, tab) = app_with("search-intro", three_needles());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        assert!(app.render.chat_panes[&tab].motion.bar_intro.is_none());

        open(&mut app);
        assert!(
            motion(&app, tab).bar_intro.is_some(),
            "Ctrl+F opened the bar"
        );
        settle(&mut app, tab);
        open(&mut app);
        assert!(
            motion(&app, tab).bar_intro.is_none(),
            "it was already showing"
        );
    }

    #[test]
    fn a_jump_pulses_the_match_it_lands_on_and_a_still_match_does_not() {
        let (mut app, tab) = app_with("search-pulse", three_needles());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        open(&mut app);
        type_text(&mut app, "needle");
        settle(&mut app, tab);
        draw(&mut terminal, &mut app);
        assert!(
            motion(&app, tab).match_pulse.is_some(),
            "typing found a match"
        );

        settle(&mut app, tab);
        draw(&mut terminal, &mut app);
        assert!(motion(&app, tab).match_pulse.is_none(), "nothing moved");

        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        draw(&mut terminal, &mut app);
        assert!(motion(&app, tab).match_pulse.is_some(), "Enter jumped");
    }

    #[test]
    fn the_match_a_jump_lands_on_is_lit_and_settles_to_the_current_tint() {
        let (mut app, tab) = app_with("search-pulse-paint", three_needles());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        open(&mut app);
        type_text(&mut app, "needle");
        let landing = draw(&mut terminal, &mut app);
        let first = |buffer: &Buffer| {
            let cell = cells_of(buffer, "needle")
                .into_iter()
                .find(|&(_, y)| y < 19)
                .expect("a match in the transcript");
            buffer[cell].bg
        };
        let lit = first(&landing);
        assert_ne!(lit, theme().search_current, "lit as it lands");
        assert_ne!(lit, theme().search_match);

        settle(&mut app, tab);
        assert_eq!(
            first(&draw(&mut terminal, &mut app)),
            theme().search_current
        );
    }

    #[test]
    fn a_query_flashes_once_as_it_stops_matching_not_on_every_key_after() {
        let (mut app, tab) = app_with("search-no-match", three_needles());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        open(&mut app);
        type_text(&mut app, "needle");
        draw(&mut terminal, &mut app);
        assert!(motion(&app, tab).no_match.is_none(), "it matches");

        type_text(&mut app, "x");
        draw(&mut terminal, &mut app);
        assert!(motion(&app, tab).no_match.is_some(), "it stopped matching");

        settle(&mut app, tab);
        type_text(&mut app, "y");
        draw(&mut terminal, &mut app);
        assert!(
            motion(&app, tab).no_match.is_none(),
            "it still finds nothing"
        );
    }
}
