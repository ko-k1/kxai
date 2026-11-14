//! Mouse input on the chat screen's region chrome: dragging the line
//! separators that size the terminal pane and sidebar, hovering them, and
//! clicking a region to focus it.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::app::App;
use crate::model::chat::RegionSeparator;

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

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    use super::super::test_support::{test_app, test_root};
    use super::*;
    use crate::model::chat::{ChatRegion, DEFAULT_TERMINAL_ROWS};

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
}
