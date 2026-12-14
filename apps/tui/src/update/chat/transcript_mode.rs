//! Keyboard transcript mode (ADR-0011 P4): `Ctrl+O` swaps the composer for a
//! mode bar and gives the keys to a row cursor. `j`/`k` move it, `v` starts a
//! row-wise selection, `y` copies, `/` searches, and `n`/`N` step through the
//! matches. The view scrolls the cursor into view and paints it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{
    App, ChatPaneRenderState, Motion, TranscriptMode, TranscriptRow, TranscriptSelection, motion,
};
use crate::model::chat::ChatTabId;

/// Handle `key` for the focused pane's transcript mode. `None` lets the key
/// through: the mode is closed and the key does not open it, or the key keeps
/// its usual meaning (`Ctrl+C`, workspace keys).
pub(super) fn on_key(app: &mut App, key: &KeyEvent) -> Option<bool> {
    let tab = app.chat_workspace()?.focused_tab_id();
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let toggle = control && matches!(key.code, KeyCode::Char('o' | 'O'));
    let open = app
        .render
        .chat_panes
        .get(&tab)
        .is_some_and(|pane| pane.transcript_mode.is_some());
    if !open {
        if !toggle || blocked(app) {
            return None;
        }
        let pane = app.render.chat_panes.entry(tab).or_default();
        let cursor = last_visible_row(pane)?;
        pane.transcript_mode = Some(TranscriptMode {
            cursor,
            mark: None,
            reveal: true,
        });
        pane.motion.bar_intro = Some(Motion::new(motion::BAR_INTRO));
        return Some(false);
    }
    if toggle {
        close(app.render.chat_panes.get_mut(&tab)?);
        return Some(false);
    }
    if super::is_control_c_key(key) {
        return None;
    }

    let pane = app.render.chat_panes.get_mut(&tab)?;
    let page = usize::from(pane.transcript.area.height).max(1);
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => move_by(pane, 1),
        KeyCode::Char('k') | KeyCode::Up => move_by(pane, -1),
        KeyCode::Char('d') if control => move_by(pane, half(page)),
        KeyCode::Char('u') if control => move_by(pane, -half(page)),
        KeyCode::PageDown => move_by(pane, signed(page)),
        KeyCode::PageUp => move_by(pane, -signed(page)),
        KeyCode::Char('g') | KeyCode::Home => move_by(pane, isize::MIN),
        KeyCode::Char('G') | KeyCode::End => move_by(pane, isize::MAX),
        KeyCode::Char('v') => {
            let mode = pane.transcript_mode.as_mut()?;
            if mode.mark.take().is_none() {
                mode.mark = Some(mode.cursor);
            }
            select_marked(pane);
        }
        KeyCode::Char('y') => {
            copy(app, tab);
        }
        KeyCode::Char('/') => super::search::open(app, tab),
        KeyCode::Char(c @ ('n' | 'N')) => {
            if let Some(search) = pane.search.as_mut() {
                super::search::step(search, c == 'n');
            }
        }
        // A selection clears first, then the mode closes.
        KeyCode::Esc => {
            let marked = pane
                .transcript_mode
                .as_mut()
                .and_then(|mode| mode.mark.take())
                .is_some();
            let selected = pane.selection.take().is_some();
            if !marked && !selected {
                close(pane);
            }
        }
        // Other keys would reach the hidden composer; the mode keeps them.
        _ => {}
    }
    Some(false)
}

/// An open dialog or picker owns the keyboard; a transcript with no entries
/// has nothing to read.
fn blocked(app: &App) -> bool {
    app.chat_model().is_none_or(|chat| {
        chat.pending_confirmation.is_some()
            || chat.show_help
            || chat.show_session_picker
            || chat.show_agent_picker
            || chat.model_picker.is_some()
            || chat.show_theme_picker
            || chat.entries.is_empty()
    })
}

/// Leave the mode, with its selection and any parked search.
fn close(pane: &mut ChatPaneRenderState) {
    if pane
        .transcript_mode
        .take()
        .is_some_and(|mode| mode.mark.is_some())
    {
        pane.selection = None;
    }
    if pane.search.as_ref().is_some_and(|search| search.parked) {
        pane.search = None;
    }
}

fn half(page: usize) -> isize {
    signed(page / 2).max(1)
}

fn signed(rows: usize) -> isize {
    isize::try_from(rows).unwrap_or(isize::MAX)
}

/// The bottom row the last frame showed.
fn last_visible_row(pane: &ChatPaneRenderState) -> Option<TranscriptRow> {
    let geometry = &pane.transcript;
    let total = *geometry.entry_starts.last()?;
    let bottom = geometry.scroll + usize::from(geometry.area.height.max(1)) - 1;
    row_at(&geometry.entry_starts, bottom.min(total.checked_sub(1)?))
}

/// The entry and line of transcript row `row`.
fn row_at(starts: &[usize], row: usize) -> Option<TranscriptRow> {
    let entry = starts
        .partition_point(|&start| start <= row)
        .checked_sub(1)?;
    (entry + 1 < starts.len()).then(|| TranscriptRow {
        entry,
        line: row - starts[entry],
    })
}

/// Move the cursor `delta` rows over the last frame's rows, clamped to the
/// transcript, and extend a marked selection with it.
fn move_by(pane: &mut ChatPaneRenderState, delta: isize) {
    let starts = &pane.transcript.entry_starts;
    let (Some(mode), Some(&total)) = (pane.transcript_mode.as_mut(), starts.last()) else {
        return;
    };
    let Some(last) = total.checked_sub(1) else {
        return;
    };
    let entry_start = starts.get(mode.cursor.entry).copied().unwrap_or(total);
    let row = (entry_start + mode.cursor.line).min(last);
    let target = row.saturating_add_signed(delta).min(last);
    if let Some(cursor) = row_at(starts, target) {
        mode.cursor = cursor;
        mode.reveal = true;
    }
    select_marked(pane);
}

/// Select the rows from the mark to the cursor, both included.
fn select_marked(pane: &mut ChatPaneRenderState) {
    let Some(mode) = pane.transcript_mode else {
        return;
    };
    let Some(mark) = mode.mark else {
        pane.selection = None;
        return;
    };
    pane.selection = row_selection(pane, mark.min(mode.cursor), mark.max(mode.cursor));
}

/// A selection over the text of rows `from..=to`.
fn row_selection(
    pane: &ChatPaneRenderState,
    from: TranscriptRow,
    to: TranscriptRow,
) -> Option<TranscriptSelection> {
    let anchor = crate::view::chat::row_text(pane, from)?;
    let head = crate::view::chat::row_text(pane, to)?;
    let key = |end: crate::app::SelectionEnd| {
        pane.entry_caches
            .get(end.start.block)
            .and_then(|cache| cache.key)
    };
    Some(TranscriptSelection {
        anchor,
        head,
        dragging: false,
        extended: true,
        keys: [key(anchor), key(head)],
    })
}

/// `y`: copy the selection (the marked rows, or one made with the mouse),
/// or else the cursor row, and leave the mode.
fn copy(app: &mut App, tab: ChatTabId) {
    let Some(pane) = app.render.chat_panes.get_mut(&tab) else {
        return;
    };
    let Some(mode) = pane.transcript_mode else {
        return;
    };
    if pane.selection.is_none() {
        pane.selection = row_selection(pane, mode.cursor, mode.cursor);
    }
    // WHY: the mode closes at once; the copied text flashing as the composer
    // comes back shows what went to the clipboard.
    if let Some(selection) = &pane.selection {
        pane.motion.copy_flash = Some((selection.range(), Motion::new(motion::COPY_FLASH)));
    }
    super::selection::copy_selection(app, tab);
    if let Some(pane) = app.render.chat_panes.get_mut(&tab) {
        pane.selection = None;
        if let Some(mode) = pane.transcript_mode.as_mut() {
            mode.mark = None;
        }
        close(pane);
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use super::super::test_support::{test_app, test_root};
    use crate::app::App;
    use crate::model::chat::{ChatEntry, ChatEntryKind, ChatModel, ChatTabId};
    use crate::theme::theme;

    fn app_with(name: &str, entries: Vec<ChatEntry>) -> (App, ChatTabId) {
        let mut app = test_app(&test_root(name));
        // WHY: the developer's own tui.toml must not change what a test sees.
        app.apply_tui_preferences(crate::app::TuiPreferences::default());
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let chat = chat_mut(&mut app, tab);
        chat.entries = entries;
        chat.auto_scroll = true;
        // The startup notice would cover transcript rows.
        chat.notifications.clear();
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

    fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        super::super::on_key(app, &KeyEvent::new(code, modifiers));
    }

    fn press(app: &mut App, c: char) {
        key(app, KeyCode::Char(c), KeyModifiers::NONE);
    }

    fn toggle(app: &mut App) {
        key(app, KeyCode::Char('o'), KeyModifiers::CONTROL);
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

    /// The text of the row painted as the cursor, if one is.
    fn cursor_row(buffer: &Buffer) -> Option<String> {
        let cursor = theme().cursor_line;
        (0..buffer.area.height)
            .find(|&y| buffer[(1, y)].bg == cursor)
            .map(|y| row_text(buffer, y).trim_end_matches('█').trim().to_string())
    }

    fn mode(app: &App, tab: ChatTabId) -> Option<crate::app::TranscriptMode> {
        app.render.chat_panes.get(&tab)?.transcript_mode
    }

    fn paragraphs() -> Vec<ChatEntry> {
        vec![
            entry(ChatEntryKind::UserMessage, "show me"),
            entry(ChatEntryKind::AssistantToken, "first\n\nsecond\n\nthird"),
        ]
    }

    /// Step the cursor up until its row reads `text`.
    fn cursor_up_to(terminal: &mut Terminal<TestBackend>, app: &mut App, text: &str) {
        let mut seen = Vec::new();
        for _ in 0..12 {
            let row = cursor_row(&draw(terminal, app));
            if row.as_deref().is_some_and(|row| row.ends_with(text)) {
                return;
            }
            seen.push(row);
            press(app, 'k');
        }
        panic!("the cursor never reached {text:?}: {seen:?}");
    }

    #[test]
    fn ctrl_o_swaps_the_composer_for_the_mode_bar_and_esc_brings_the_draft_back() {
        let (mut app, tab) = app_with("transcript-mode-open", paragraphs());
        chat_mut(&mut app, tab).input = "my draft".into();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);

        assert!(app.render.chat_panes[&tab].motion.bar_intro.is_none());
        toggle(&mut app);
        assert!(
            app.render.chat_panes[&tab].motion.bar_intro.is_some(),
            "the bar plays its intro"
        );
        press(&mut app, 'x');
        let text = screen(&draw(&mut terminal, &mut app));
        assert!(text.contains(" Transcript "), "{text}");
        assert!(text.contains("v select"), "{text}");
        assert!(!text.contains("my draft"), "{text}");
        assert_eq!(chat_mut(&mut app, tab).input, "my draft", "keys stay out");

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(mode(&app, tab).is_none());
        let text = screen(&draw(&mut terminal, &mut app));
        assert!(text.contains("my draft"), "{text}");
        assert!(!text.contains(" Transcript "), "{text}");

        toggle(&mut app);
        assert!(mode(&app, tab).is_some());
        toggle(&mut app);
        assert!(mode(&app, tab).is_none(), "ctrl+o closes too");
    }

    #[test]
    fn an_empty_transcript_or_an_open_dialog_keeps_the_mode_closed() {
        let (mut app, tab) = app_with("transcript-mode-empty", vec![]);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        toggle(&mut app);
        assert!(mode(&app, tab).is_none());

        let (mut app, tab) = app_with("transcript-mode-help", paragraphs());
        draw(&mut terminal, &mut app);
        chat_mut(&mut app, tab).show_help = true;
        toggle(&mut app);
        assert!(mode(&app, tab).is_none());
    }

    #[test]
    fn the_cursor_is_painted_and_the_viewport_follows_it() {
        let mut entries = Vec::new();
        for n in 0..30 {
            entries.push(entry(ChatEntryKind::UserMessage, &format!("prompt {n:02}")));
        }
        let (mut app, tab) = app_with("transcript-mode-move", entries);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let before = draw(&mut terminal, &mut app);
        assert!(cursor_row(&before).is_none(), "no cursor outside the mode");

        toggle(&mut app);
        let buffer = draw(&mut terminal, &mut app);
        assert!(cursor_row(&buffer).is_some(), "cursor painted");
        assert!(screen(&buffer).contains("prompt 29"));
        let start = mode(&app, tab).unwrap().cursor;

        press(&mut app, 'g');
        let buffer = draw(&mut terminal, &mut app);
        assert!(screen(&buffer).contains("prompt 00"), "{}", screen(&buffer));
        assert!(!screen(&buffer).contains("prompt 29"));
        assert!(cursor_row(&buffer).is_some());
        let top = mode(&app, tab).unwrap().cursor;
        assert_eq!(top.entry, 0);
        assert!(top < start);

        press(&mut app, 'G');
        let buffer = draw(&mut terminal, &mut app);
        assert!(screen(&buffer).contains("prompt 29"));
        assert_eq!(mode(&app, tab).unwrap().cursor, start);

        let at = mode(&app, tab).unwrap().cursor;
        press(&mut app, 'k');
        assert!(mode(&app, tab).unwrap().cursor < at);
        press(&mut app, 'j');
        assert_eq!(mode(&app, tab).unwrap().cursor, at);
        press(&mut app, 'j');
        assert_eq!(mode(&app, tab).unwrap().cursor, at, "clamped at the bottom");
    }

    #[test]
    fn v_marks_rows_and_y_copies_them_and_closes_the_mode() {
        let (mut app, tab) = app_with("transcript-mode-copy", paragraphs());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        toggle(&mut app);
        cursor_up_to(&mut terminal, &mut app, "second");

        press(&mut app, 'v');
        press(&mut app, 'k');
        let buffer = draw(&mut terminal, &mut app);
        assert!(cursor_row(&buffer).unwrap().ends_with("first"));
        assert!(screen(&buffer).contains("selecting"), "{}", screen(&buffer));

        press(&mut app, 'y');
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52("first\nsecond").unwrap()]
        );
        assert!(mode(&app, tab).is_none());
        assert!(app.render.chat_panes[&tab].selection.is_none());
    }

    /// Where `needle` (ASCII) first shows in the transcript rows.
    fn cell_of(buffer: &Buffer, needle: &str) -> (u16, u16) {
        (0..19)
            .find_map(|y| {
                let row = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>();
                row.find(needle).map(|x| (x as u16, y))
            })
            .unwrap_or_else(|| panic!("{needle:?} on screen:\n{}", screen(buffer)))
    }

    #[test]
    fn y_flashes_the_copied_row_as_the_composer_comes_back() {
        let (mut app, tab) = app_with("transcript-mode-copy-flash", paragraphs());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        toggle(&mut app);
        cursor_up_to(&mut terminal, &mut app, "second");

        press(&mut app, 'y');
        assert!(mode(&app, tab).is_none(), "the mode closed at once");
        let buffer = draw(&mut terminal, &mut app);
        let tint = crate::theme::mix_colors(theme().diff_add_bg, theme().success, 30);
        assert_eq!(
            buffer[cell_of(&buffer, "second")].bg,
            tint,
            "the copied row"
        );
        assert_ne!(
            buffer[cell_of(&buffer, "first")].bg,
            tint,
            "a row not copied"
        );
        assert!(
            !screen(&buffer).contains(" Transcript "),
            "the composer is back"
        );

        app.render.chat_panes.get_mut(&tab).unwrap().motion.finish();
        let buffer = draw(&mut terminal, &mut app);
        assert_ne!(
            buffer[cell_of(&buffer, "second")].bg,
            tint,
            "the flash ended"
        );
    }

    #[test]
    fn y_alone_copies_the_cursor_row() {
        let (mut app, _tab) = app_with("transcript-mode-copy-row", paragraphs());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        toggle(&mut app);
        cursor_up_to(&mut terminal, &mut app, "second");

        press(&mut app, 'y');
        assert_eq!(
            app.render.terminal_writes,
            vec![crate::clipboard::osc52("second").unwrap()]
        );
    }

    #[test]
    fn esc_clears_a_selection_before_it_closes_the_mode() {
        let (mut app, tab) = app_with("transcript-mode-esc", paragraphs());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        toggle(&mut app);
        cursor_up_to(&mut terminal, &mut app, "second");
        press(&mut app, 'v');
        press(&mut app, 'k');
        assert!(app.render.chat_panes[&tab].selection.is_some());

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.render.chat_panes[&tab].selection.is_none());
        assert!(mode(&app, tab).is_some_and(|mode| mode.mark.is_none()));

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(mode(&app, tab).is_none());
    }

    #[test]
    fn slash_searches_esc_parks_it_and_n_moves_the_cursor_to_each_match() {
        let (mut app, tab) = app_with(
            "transcript-mode-search",
            vec![
                entry(ChatEntryKind::UserMessage, "where is the needle"),
                entry(
                    ChatEntryKind::AssistantToken,
                    "One needle here.\n\nplain\n\nAnd a needle there.",
                ),
            ],
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        draw(&mut terminal, &mut app);
        toggle(&mut app);
        press(&mut app, '/');
        for c in "needle".chars() {
            press(&mut app, c);
        }
        let text = screen(&draw(&mut terminal, &mut app));
        assert!(text.contains(" Find "), "{text}");

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        let buffer = draw(&mut terminal, &mut app);
        let text = screen(&buffer);
        assert!(!text.contains(" Find "), "{text}");
        assert!(text.contains(" Transcript "), "{text}");
        let search = app.render.chat_panes[&tab].search.as_ref().unwrap();
        assert_eq!(search.matches.len(), 3);
        let shown = format!("{}/3", search.current.unwrap() + 1);
        assert!(text.contains(&shown), "{text}");

        let mut rows = Vec::new();
        for _ in 0..3 {
            press(&mut app, 'n');
            rows.push(cursor_row(&draw(&mut terminal, &mut app)).unwrap());
        }
        assert!(rows.iter().all(|row| row.contains("needle")), "{rows:?}");
        rows.sort();
        rows.dedup();
        assert_eq!(rows.len(), 3, "each match's row in turn");

        press(&mut app, 'N');
        let row = cursor_row(&draw(&mut terminal, &mut app)).unwrap();
        assert!(row.contains("needle"), "{row}");

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(mode(&app, tab).is_none());
        assert!(
            app.render.chat_panes[&tab].search.is_none(),
            "a parked search goes with the mode"
        );
    }
}
