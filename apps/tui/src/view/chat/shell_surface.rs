use ratatui::{
    Frame,
    buffer::Cell as BufferCell,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph},
};
use tui_term::{
    vt100,
    widget::{PseudoTerminal, Screen as TerminalScreen},
};

use crate::shell::ShellRenderSnapshot;
use crate::theme::*;

/// What the terminal pane showed this frame; the separator above it names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TerminalState {
    /// The focused tab has no shell yet.
    None,
    Starting,
    Running,
    Exited,
}

/// The visible rows of a shell screen, with the cursor shown only where the
/// terminal pane has focus.
struct ScreenRegion<'a> {
    screen: &'a vt100::Screen,
    rows: u16,
    cols: u16,
    show_cursor: bool,
}

impl TerminalScreen for ScreenRegion<'_> {
    type C = vt100::Cell;

    fn cell(&self, row: u16, col: u16) -> Option<&Self::C> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        self.screen.cell(row, col)
    }

    fn hide_cursor(&self) -> bool {
        !self.show_cursor || self.screen.hide_cursor()
    }

    fn cursor_position(&self) -> (u16, u16) {
        self.screen.cursor_position()
    }
}

/// The terminal pane's content area inside `area`: a one-column gutter on
/// each side, matching the transcript's, and no frame.
pub(super) fn terminal_content_area(area: Rect) -> Rect {
    if area.width <= 2 {
        return area;
    }
    Rect {
        x: area.x + 1,
        width: area.width - 2,
        ..area
    }
}

/// Draw the focused tab's shell into the terminal pane `area` (below its
/// separator). `muted` dims it while a confirmation owns input.
pub(super) fn render_terminal_pane(
    f: &mut Frame,
    session: Option<uuid::Uuid>,
    prepare_shell: &mut dyn FnMut(uuid::Uuid, u16, u16) -> Option<ShellRenderSnapshot>,
    area: Rect,
    focused: bool,
    muted: bool,
) -> TerminalState {
    let background = Block::default().style(Style::default().bg(theme().background));
    f.render_widget(background, area);
    let content = terminal_content_area(area);
    if content.width == 0 || content.height == 0 {
        return TerminalState::None;
    }

    let Some(shell) =
        session.and_then(|session_id| prepare_shell(session_id, content.width, content.height))
    else {
        render_terminal_hint(
            f,
            content,
            if focused {
                "No shell for this tab · Enter starts one"
            } else {
                "No shell for this tab · ! starts one"
            },
        );
        return TerminalState::None;
    };
    let state = if !shell.alive {
        TerminalState::Exited
    } else if !shell.has_output {
        TerminalState::Starting
    } else {
        TerminalState::Running
    };

    let Some(screen) = shell.screen else {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Shell output unavailable",
                Style::default().fg(theme().error),
            ))),
            content,
        );
        return state;
    };
    if state == TerminalState::Starting {
        render_terminal_hint(f, content, "Starting shell...");
    } else if muted {
        render_muted_screen(f, &screen, content);
    } else {
        let region = ScreenRegion {
            screen: &screen,
            rows: content.height,
            cols: content.width,
            show_cursor: focused && state == TerminalState::Running,
        };
        f.render_widget(PseudoTerminal::new(&region), content);
        remap_shell_area(f, content);
    }
    state
}

fn render_terminal_hint(f: &mut Frame, area: Rect, text: &str) {
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text.to_string(),
            Style::default().fg(theme().muted),
        ))),
        area,
    );
}

fn render_muted_screen(f: &mut Frame, screen: &vt100::Screen, area: Rect) {
    let lines: Vec<Line> = screen
        .rows(0, area.width)
        .take(area.height as usize)
        .map(|row| Line::from(Span::styled(row, Style::default().fg(theme().muted))))
        .collect();
    f.render_widget(Paragraph::new(Text::from(lines)), area);
}

fn remap_shell_area(f: &mut Frame, area: Rect) {
    let enabled = shell_theme_colors();
    if !enabled {
        return;
    }
    let colors = theme();
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = f.buffer_mut().cell_mut((x, y)) {
                remap_shell_cell(cell, colors, enabled);
            }
        }
    }
}

fn remap_shell_cell(cell: &mut BufferCell, colors: Theme, enabled: bool) {
    if !enabled {
        return;
    }
    cell.fg = remap_shell_color(cell.fg, colors.text, colors);
    cell.bg = remap_shell_color(cell.bg, colors.background, colors);
}

fn remap_shell_color(color: Color, default: Color, colors: Theme) -> Color {
    match color {
        Color::Reset => default,
        Color::Indexed(index @ 0..=7) => shell_ansi_color(index, colors),
        Color::Indexed(index @ 8..=15) => {
            bright_shell_color(shell_ansi_color(index - 8, colors), colors)
        }
        _ => color,
    }
}

fn shell_ansi_color(index: u8, colors: Theme) -> Color {
    match index {
        0 => colors.background,
        1 => colors.error,
        2 => colors.success,
        3 => colors.warn,
        4 => colors.accent,
        5 => colors.accent_alt,
        6 => match (colors.accent_alt, colors.success) {
            (Color::Rgb(..), Color::Rgb(..)) => blend(colors.accent_alt, colors.success, 0.5),
            _ => Color::Cyan,
        },
        _ => colors.muted,
    }
}

fn bright_shell_color(color: Color, colors: Theme) -> Color {
    match color {
        Color::Reset => colors.muted,
        Color::Black => Color::DarkGray,
        Color::Red => Color::LightRed,
        Color::Green => Color::LightGreen,
        Color::Yellow => Color::LightYellow,
        Color::Blue => Color::LightBlue,
        Color::Magenta => Color::LightMagenta,
        Color::Cyan => Color::LightCyan,
        Color::Gray => Color::White,
        Color::DarkGray => Color::Gray,
        Color::Rgb(..) => blend(color, colors.text, 0.3),
        _ => color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Modifier;

    #[test]
    fn terminal_content_keeps_a_one_column_gutter_and_no_frame() {
        assert_eq!(
            terminal_content_area(Rect::new(0, 30, 80, 10)),
            Rect::new(1, 30, 78, 10)
        );
        assert_eq!(
            terminal_content_area(Rect::new(0, 0, 2, 5)),
            Rect::new(0, 0, 2, 5)
        );
    }

    #[test]
    fn the_cursor_shows_only_in_a_focused_terminal() {
        let parser = vt100::Parser::new(5, 20, 100);
        let screen = parser.screen().clone();
        let focused = ScreenRegion {
            screen: &screen,
            rows: 5,
            cols: 20,
            show_cursor: true,
        };
        let unfocused = ScreenRegion {
            show_cursor: false,
            ..focused
        };
        assert!(!focused.hide_cursor());
        assert!(unfocused.hide_cursor());
    }

    #[test]
    fn shell_theme_colors_remap_defaults_and_ansi_palette() {
        let colors = preview_theme("gruvbox").unwrap();
        let mut cell = BufferCell::default();
        cell.modifier = Modifier::BOLD | Modifier::ITALIC | Modifier::UNDERLINED;

        remap_shell_cell(&mut cell, colors, true);
        assert_eq!(cell.fg, colors.text);
        assert_eq!(cell.bg, colors.background);
        assert_eq!(
            cell.modifier,
            Modifier::BOLD | Modifier::ITALIC | Modifier::UNDERLINED
        );

        let normal = [
            colors.background,
            colors.error,
            colors.success,
            colors.warn,
            colors.accent,
            colors.accent_alt,
            blend(colors.accent_alt, colors.success, 0.5),
            colors.muted,
        ];
        for (index, expected) in normal.into_iter().enumerate() {
            cell.fg = Color::Indexed(index as u8);
            cell.bg = Color::Indexed(index as u8);
            remap_shell_cell(&mut cell, colors, true);
            assert_eq!(cell.fg, expected);
            assert_eq!(cell.bg, expected);

            cell.fg = Color::Indexed(index as u8 + 8);
            cell.bg = Color::Indexed(index as u8 + 8);
            remap_shell_cell(&mut cell, colors, true);
            let expected = blend(expected, colors.text, 0.3);
            assert_eq!(cell.fg, expected);
            assert_eq!(cell.bg, expected);
        }

        for preserved in [Color::Indexed(16), Color::Indexed(255), Color::Rgb(1, 2, 3)] {
            cell.fg = preserved;
            cell.bg = preserved;
            remap_shell_cell(&mut cell, colors, true);
            assert_eq!(cell.fg, preserved);
            assert_eq!(cell.bg, preserved);
        }
    }

    #[test]
    fn disabled_shell_theme_colors_leave_cells_exactly_unchanged() {
        let colors = preview_theme("gruvbox").unwrap();
        let mut cell = BufferCell::default();
        cell.set_symbol("x");
        cell.fg = Color::Indexed(2);
        cell.bg = Color::Rgb(1, 2, 3);
        cell.modifier = Modifier::BOLD | Modifier::REVERSED | Modifier::DIM;
        let original = cell.clone();

        remap_shell_cell(&mut cell, colors, false);

        assert_eq!(cell, original);
    }
}
