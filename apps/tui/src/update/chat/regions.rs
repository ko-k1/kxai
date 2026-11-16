//! Mouse input on the chat screen's region chrome: dragging the line
//! separators that size the terminal pane and sidebar, hovering them, and
//! clicking a region to focus it.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::app::App;
use crate::model::chat::RegionSeparator;
use crate::model::sidebar::{SidebarAction, SidebarTab};

/// Presses this close together on one sidebar row count as a double click.
const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(400);
/// Rows a wheel notch moves in the sidebar.
const WHEEL_ROWS: isize = 3;

/// Handle `ev` if it belongs to a separator or the terminal pane; `true`
/// when it was consumed.
pub(super) fn on_mouse(app: &mut App, ev: &MouseEvent) -> bool {
    let pos = Position::new(ev.column, ev.row);
    let workspace_render = &mut app.render.chat_workspace;

    // A held separator follows the pointer until release, like the
    // scrollbar, so a fast drag that overshoots the line keeps resizing.
    if let Some(separator) = workspace_render.dragging_separator {
        match ev.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                let position = match separator {
                    RegionSeparator::Terminal => ev.row,
                    RegionSeparator::Sidebar => ev.column,
                };
                app.drag_region_separator(separator, position);
                return true;
            }
            MouseEventKind::Up(MouseButton::Left) => {
                workspace_render.dragging_separator = None;
                return true;
            }
            _ => workspace_render.dragging_separator = None,
        }
    }

    if workspace_render
        .ide_areas
        .sidebar
        .is_some_and(|area| area.contains(pos))
    {
        return on_sidebar_mouse(app, ev, pos);
    }

    match ev.kind {
        MouseEventKind::Moved => {
            // Not consumed: tab and transcript hover still follow the pointer.
            workspace_render.hovered_separator = workspace_render.separator_at(pos);
            false
        }
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(separator) = workspace_render.separator_at(pos) {
                workspace_render.dragging_separator = Some(separator);
                return true;
            }
            if workspace_render
                .ide_areas
                .terminal
                .is_some_and(|area| area.contains(pos))
            {
                app.focus_terminal_pane();
                return true;
            }
            false
        }
        _ => false,
    }
}

/// A press or wheel notch over the sidebar; always consumed so it never
/// reaches the transcript beneath.
fn on_sidebar_mouse(app: &mut App, ev: &MouseEvent, pos: Position) -> bool {
    let wheel = match ev.kind {
        MouseEventKind::ScrollUp => -WHEEL_ROWS,
        MouseEventKind::ScrollDown => WHEEL_ROWS,
        MouseEventKind::Down(MouseButton::Left) => 0,
        MouseEventKind::Moved => {
            app.render.chat_workspace.hovered_separator = None;
            return false;
        }
        _ => return true,
    };
    let model = &mut app.sidebar.model;
    if wheel != 0 {
        match model.tab {
            SidebarTab::Files => model.files.move_by(wheel),
            SidebarTab::Changes => match model.changes.diff.as_mut() {
                Some(diff) => diff.scroll = diff.scroll.saturating_add_signed(wheel),
                None => model.changes.move_by(wheel),
            },
        }
        return true;
    }

    app.focus_sidebar();
    let render = &mut app.render.chat_workspace;
    if let Some(tab) = render
        .sidebar_tabs
        .iter()
        .find_map(|(tab, area)| area.contains(pos).then_some(*tab))
    {
        render.sidebar_scroll = 0;
        let action = app.sidebar.model.switch_to(tab);
        app.run_sidebar_action(action);
        return true;
    }
    let list = render.sidebar_list;
    if !list.contains(pos) {
        return true;
    }
    let index = render.sidebar_scroll + usize::from(pos.y - list.y);
    let now = std::time::Instant::now();
    let double = render
        .sidebar_last_press
        .is_some_and(|(at, last)| last == index && now.duration_since(at) <= DOUBLE_CLICK);
    render.sidebar_last_press = Some((now, index));

    let model = &mut app.sidebar.model;
    let action = match model.tab {
        SidebarTab::Files => {
            if index >= model.files.rows().len() {
                return true;
            }
            model.files.select(index);
            let is_directory = model
                .files
                .selected_row()
                .is_some_and(|row| row.is_directory);
            // Folders open on one click; a file is mentioned on two, so a
            // click that only selects it does not touch the draft.
            if is_directory || double {
                model.files.activate()
            } else {
                SidebarAction::None
            }
        }
        SidebarTab::Changes if model.changes.diff.is_none() => {
            if index >= model.changes.items.len() {
                return true;
            }
            model.changes.select(index);
            model.changes.open_selected()
        }
        SidebarTab::Changes => SidebarAction::None,
    };
    app.run_sidebar_action(action);
    true
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    use super::super::test_support::{test_app, test_root};
    use super::*;
    use crate::model::chat::{ChatRegion, DEFAULT_TERMINAL_ROWS};
    use crate::model::sidebar::SidebarTab;

    const WIDTH: u16 = 100;
    const HEIGHT: u16 = 40;

    fn draw(terminal: &mut Terminal<TestBackend>, app: &mut App) -> Buffer {
        terminal
            .draw(|f| crate::view::draw(f, app))
            .unwrap()
            .buffer
            .clone()
    }

    fn row_text(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect()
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

    fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        assert!(!super::super::on_key(app, &KeyEvent::new(code, modifiers)));
    }

    /// An app whose terminal pane is shown (with no shell started) and drawn
    /// once, so hit areas are current.
    fn app_with_terminal(name: &str) -> (App, Terminal<TestBackend>, Buffer) {
        let root = test_root(name);
        let mut app = test_app(&root);
        app.chat_workspace_mut().unwrap().ide.show_terminal();
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        (app, terminal, buffer)
    }

    fn terminal_separator_row(app: &App) -> u16 {
        app.render
            .chat_workspace
            .ide_areas
            .terminal_separator
            .expect("terminal separator drawn")
            .y
    }

    fn focus(app: &App) -> ChatRegion {
        app.chat_workspace().unwrap().ide.focus()
    }

    #[test]
    fn the_terminal_pane_draws_below_a_labelled_line_with_the_composer_still_shown() {
        let (app, _terminal, buffer) = app_with_terminal("regions-draw");
        let separator = terminal_separator_row(&app);
        let line = row_text(&buffer, separator);

        assert!(line.starts_with("─ Terminal "), "{line:?}");
        assert!(line.contains("Ctrl+X hide"), "{line:?}");
        // WHY: the old shell replaced the composer; the pane must not.
        let above: String = (0..separator).map(|y| row_text(&buffer, y)).collect();
        assert!(
            above.contains("╭") || above.contains("┌"),
            "composer frame gone"
        );
        let below: String = (separator + 1..HEIGHT)
            .map(|y| row_text(&buffer, y))
            .collect();
        assert!(below.contains("No shell for this tab"), "{below}");
        // A line separator, not a frame: no box corners in the pane.
        assert!(!below.contains('┌') && !below.contains('╭'), "{below}");
    }

    #[test]
    fn opening_resizing_and_hiding_the_terminal_replays_cleanly_on_both_terminals() {
        use crate::runtime::terminal_model::{Replay, TerminalWidths};

        let root = test_root("regions-replay");
        let mut app = test_app(&root);
        app.chat_model_mut().unwrap().input = "draft with ▶️ and 漢字".into();
        let area = ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT);
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
        let mut replays = [TerminalWidths::PerCluster, TerminalWidths::PerCodePoint]
            .map(|widths| (widths, Replay::new(area, widths)));
        let mut check = |frame: &Buffer, step: &str| {
            for (widths, replay) in &mut replays {
                let shown = replay.draw(frame);
                assert_eq!(
                    shown.rows(),
                    shown.expected_rows(frame),
                    "{widths:?} {step}"
                );
            }
        };

        // WHY a chat frame first: a diff from a blank screen hides cells a
        // later frame forgets to clear.
        check(&draw(&mut terminal, &mut app), "chat only");
        app.chat_workspace_mut().unwrap().ide.show_terminal();
        check(&draw(&mut terminal, &mut app), "terminal opened");
        let separator = terminal_separator_row(&app);
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (3, separator),
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            (3, separator - 6),
        );
        check(&draw(&mut terminal, &mut app), "terminal grown");
        mouse(
            &mut app,
            MouseEventKind::Up(MouseButton::Left),
            (3, separator - 6),
        );
        app.hide_shell_pane();
        check(&draw(&mut terminal, &mut app), "terminal hidden");
    }

    #[test]
    fn a_hidden_terminal_draws_no_separator() {
        let root = test_root("regions-hidden");
        let mut app = test_app(&root);
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
        let buffer = draw(&mut terminal, &mut app);

        assert_eq!(app.render.chat_workspace.ide_areas.terminal, None);
        let screen: String = (0..HEIGHT).map(|y| row_text(&buffer, y)).collect();
        assert!(!screen.contains("Terminal"), "{screen}");
    }

    #[test]
    fn dragging_the_terminal_separator_resizes_the_pane() {
        let (mut app, mut terminal, _) = app_with_terminal("regions-drag");
        let separator = terminal_separator_row(&app);

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (10, separator),
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            (10, separator - 5),
        );
        mouse(
            &mut app,
            MouseEventKind::Up(MouseButton::Left),
            (10, separator - 5),
        );
        draw(&mut terminal, &mut app);

        assert_eq!(terminal_separator_row(&app), separator - 5);
        assert_eq!(
            app.chat_workspace().unwrap().ide.terminal_rows,
            DEFAULT_TERMINAL_ROWS + 5
        );
        assert_eq!(app.render.chat_workspace.dragging_separator, None);
    }

    #[test]
    fn a_drag_that_starts_off_the_separator_resizes_nothing() {
        let (mut app, _terminal, _) = app_with_terminal("regions-drag-miss");
        let separator = terminal_separator_row(&app);

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (10, separator - 3),
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            (10, separator - 8),
        );
        mouse(
            &mut app,
            MouseEventKind::Up(MouseButton::Left),
            (10, separator - 8),
        );

        assert_eq!(
            app.chat_workspace().unwrap().ide.terminal_rows,
            DEFAULT_TERMINAL_ROWS
        );
    }

    #[test]
    fn hovering_the_separator_marks_it_for_highlighting() {
        let (mut app, _terminal, _) = app_with_terminal("regions-hover");
        let separator = terminal_separator_row(&app);

        mouse(&mut app, MouseEventKind::Moved, (10, separator));
        assert_eq!(
            app.render.chat_workspace.hovered_separator,
            Some(RegionSeparator::Terminal)
        );
        mouse(&mut app, MouseEventKind::Moved, (10, separator - 1));
        assert_eq!(app.render.chat_workspace.hovered_separator, None);
    }

    #[test]
    fn clicking_moves_focus_between_the_terminal_and_the_chat() {
        let (mut app, _terminal, _) = app_with_terminal("regions-click");
        let separator = terminal_separator_row(&app);
        app.chat_workspace_mut()
            .unwrap()
            .ide
            .set_focus(ChatRegion::Panes);

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (10, separator + 2),
        );
        assert_eq!(focus(&app), ChatRegion::Terminal);
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), (10, 5));
        assert_eq!(focus(&app), ChatRegion::Panes);
    }

    #[test]
    fn keys_reach_the_composer_while_the_terminal_shows_unfocused() {
        let (mut app, _terminal, _) = app_with_terminal("regions-composer");

        key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(app.chat_model().unwrap().input, "", "terminal owns keys");

        app.chat_workspace_mut()
            .unwrap()
            .ide
            .set_focus(ChatRegion::Panes);
        key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(app.chat_model().unwrap().input, "a");
        assert!(app.shell_pane_visible());
    }

    #[test]
    fn ctrl_j_and_ctrl_k_move_focus_to_the_terminal_and_back() {
        let (mut app, _terminal, _) = app_with_terminal("regions-ctrl-jk");
        app.chat_workspace_mut()
            .unwrap()
            .ide
            .set_focus(ChatRegion::Panes);

        key(&mut app, KeyCode::Char('j'), KeyModifiers::CONTROL);
        assert_eq!(focus(&app), ChatRegion::Terminal);
        key(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert_eq!(focus(&app), ChatRegion::Panes);

        app.hide_shell_pane();
        key(&mut app, KeyCode::Char('j'), KeyModifiers::CONTROL);
        assert_eq!(focus(&app), ChatRegion::Panes, "hidden terminal took focus");
    }

    #[test]
    fn alt_shift_arrows_resize_a_shown_terminal() {
        let (mut app, _terminal, _) = app_with_terminal("regions-keys-resize");
        let shift_alt = KeyModifiers::ALT | KeyModifiers::SHIFT;

        key(&mut app, KeyCode::Up, shift_alt);
        key(&mut app, KeyCode::Up, shift_alt);
        key(&mut app, KeyCode::Down, shift_alt);
        assert_eq!(
            app.chat_workspace().unwrap().ide.terminal_rows,
            DEFAULT_TERMINAL_ROWS + 1
        );

        app.hide_shell_pane();
        key(&mut app, KeyCode::Up, shift_alt);
        assert_eq!(
            app.chat_workspace().unwrap().ide.terminal_rows,
            DEFAULT_TERMINAL_ROWS + 1,
            "a hidden terminal resized"
        );
    }

    #[test]
    fn without_a_shell_ctrl_x_hides_the_pane_and_other_keys_do_nothing() {
        let (mut app, _terminal, _) = app_with_terminal("regions-no-shell");

        key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
        assert!(app.shell_pane_visible());
        assert!(app.shell.sessions.is_empty());

        key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert!(!app.shell_pane_visible());
        assert_eq!(focus(&app), ChatRegion::Panes);
    }

    #[test]
    fn enter_in_a_terminal_without_a_shell_starts_one() {
        let (mut app, _terminal, _) = app_with_terminal("regions-enter-starts");

        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);

        assert_eq!(app.shell.sessions.len(), 1);
        assert!(app.active_shell_is_alive());
        assert_eq!(focus(&app), ChatRegion::Terminal);
    }

    /// An app opened in a fresh project directory holding `src/main.rs`
    /// and `README.md`, drawn once at `width` columns.
    fn app_in_project(name: &str, width: u16) -> (App, Terminal<TestBackend>, tempfile::TempDir) {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("src")).unwrap();
        std::fs::write(project.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(project.path().join("README.md"), "# hi\n").unwrap();
        let root = test_root(name);
        let mut app = test_app(&root);
        let dir = project.path().to_string_lossy().to_string();
        app.session.terminal_dir = dir.clone();
        app.session.current_dir = dir;
        let mut terminal = Terminal::new(TestBackend::new(width, HEIGHT)).unwrap();
        draw(&mut terminal, &mut app);
        (app, terminal, project)
    }

    fn wait_for_sidebar(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.sidebar.model.is_loading() {
            app.poll_sidebar();
            assert!(std::time::Instant::now() < deadline, "sidebar never loaded");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn screen(buffer: &Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| row_text(buffer, y) + "\n")
            .collect()
    }

    #[test]
    fn ctrl_b_opens_the_sidebar_on_the_opened_directory_and_closes_it() {
        let (mut app, mut terminal, _project) = app_in_project("regions-sidebar-open", WIDTH);

        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
        assert!(app.sidebar_visible());
        assert_eq!(focus(&app), ChatRegion::Sidebar);
        wait_for_sidebar(&mut app);
        let buffer = draw(&mut terminal, &mut app);
        let sidebar = app.render.chat_workspace.ide_areas.sidebar.unwrap();
        let shown = screen(&buffer);
        assert!(shown.contains("Files  Changes"), "{shown}");
        // Nerd Font icons by default: a closed folder glyph, not `▸`.
        assert!(shown.contains("\u{f07b} src"), "{shown}");
        assert!(shown.contains("\u{e73e} README.md"), "{shown}");
        assert!(row_text(&buffer, 5).chars().nth(usize::from(sidebar.x - 1)) == Some('│'));

        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
        assert!(!app.sidebar_visible());
        assert_eq!(focus(&app), ChatRegion::Panes);
    }

    #[test]
    fn the_sidebar_stays_hidden_when_the_window_is_too_narrow() {
        let narrow = crate::model::chat::IdeLayout::min_width_with_sidebar() - 1;
        let (mut app, mut terminal, _project) = app_in_project("regions-sidebar-narrow", narrow);

        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);

        assert!(!app.sidebar_visible());
        let notice = &app.chat_model().unwrap().notifications;
        assert!(
            notice.iter().any(|n| n.text.contains("too narrow")),
            "{notice:?}"
        );
        draw(&mut terminal, &mut app);
        assert_eq!(app.render.chat_workspace.ide_areas.sidebar, None);
    }

    #[test]
    fn enter_on_a_file_mentions_it_in_the_composer_and_typing_never_leaks() {
        let (mut app, mut terminal, _project) = app_in_project("regions-sidebar-mention", WIDTH);
        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
        wait_for_sidebar(&mut app);
        draw(&mut terminal, &mut app);

        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(
            app.chat_model().unwrap().input,
            "",
            "sidebar key reached the composer"
        );

        key(&mut app, KeyCode::Enter, KeyModifiers::NONE); // open `src`
        key(&mut app, KeyCode::Down, KeyModifiers::NONE);
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE); // mention src/main.rs

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.input, "@src/main.rs ");
        assert_eq!(chat.completed_mentions()[0].target, "src/main.rs");
        assert_eq!(focus(&app), ChatRegion::Panes);
    }

    #[test]
    fn ctrl_l_and_ctrl_h_move_focus_to_the_sidebar_and_back() {
        let (mut app, mut terminal, _project) = app_in_project("regions-sidebar-focus", WIDTH);
        key(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(focus(&app), ChatRegion::Panes, "hidden sidebar took focus");

        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
        draw(&mut terminal, &mut app);
        key(&mut app, KeyCode::Char('h'), KeyModifiers::CONTROL);
        assert_eq!(focus(&app), ChatRegion::Panes);
        key(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(focus(&app), ChatRegion::Sidebar);
    }

    #[test]
    fn ctrl_b_inside_the_terminal_is_left_to_the_shell() {
        let (mut app, _terminal, _project) = app_in_project("regions-sidebar-shell", WIDTH);
        app.chat_workspace_mut().unwrap().ide.show_terminal();

        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);

        assert!(!app.sidebar_visible());
    }

    #[test]
    fn clicking_the_changes_tab_switches_and_reports_a_non_repository() {
        let (mut app, mut terminal, _project) = app_in_project("regions-sidebar-tabs", WIDTH);
        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
        wait_for_sidebar(&mut app);
        draw(&mut terminal, &mut app);
        let (_, changes_tab) = app.render.chat_workspace.sidebar_tabs[1];

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (changes_tab.x, changes_tab.y),
        );
        assert_eq!(app.sidebar.model.tab, SidebarTab::Changes);
        wait_for_sidebar(&mut app);
        let shown = screen(&draw(&mut terminal, &mut app));
        assert!(shown.contains("not a git repository"), "{shown}");
    }

    #[test]
    fn dragging_the_sidebar_separator_resizes_it_and_replays_cleanly() {
        use crate::runtime::terminal_model::{Replay, TerminalWidths};

        let (mut app, mut terminal, _project) = app_in_project("regions-sidebar-drag", WIDTH);
        let area = ratatui::layout::Rect::new(0, 0, WIDTH, HEIGHT);
        let mut replays = [TerminalWidths::PerCluster, TerminalWidths::PerCodePoint]
            .map(|widths| (widths, Replay::new(area, widths)));
        let mut check = |frame: &Buffer, step: &str| {
            for (widths, replay) in &mut replays {
                let shown = replay.draw(frame);
                assert_eq!(
                    shown.rows(),
                    shown.expected_rows(frame),
                    "{widths:?} {step}"
                );
            }
        };
        check(&draw(&mut terminal, &mut app), "chat only");
        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
        wait_for_sidebar(&mut app);
        check(&draw(&mut terminal, &mut app), "sidebar opened");
        let separator = app
            .render
            .chat_workspace
            .ide_areas
            .sidebar_separator
            .unwrap();

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (separator.x, 10),
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            (separator.x - 10, 10),
        );
        mouse(
            &mut app,
            MouseEventKind::Up(MouseButton::Left),
            (separator.x - 10, 10),
        );
        check(&draw(&mut terminal, &mut app), "sidebar widened");

        assert_eq!(
            app.render
                .chat_workspace
                .ide_areas
                .sidebar_separator
                .unwrap()
                .x,
            separator.x - 10
        );
        key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
        check(&draw(&mut terminal, &mut app), "sidebar closed");
    }
}
