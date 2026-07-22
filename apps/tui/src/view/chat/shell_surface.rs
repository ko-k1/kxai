use std::collections::HashMap;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};
use tui_term::{
    vt100,
    widget::{PseudoTerminal, Screen as TerminalScreen},
};

use crate::shell::ShellSession;
use crate::view::theme::*;

const SHELL_OUTPUT_BAND_HEIGHT: u16 = 10;

struct ScreenRegion<'a> {
    screen: &'a vt100::Screen,
    row_offset: u16,
    rows: u16,
    source_rows: u16,
    cols: u16,
    show_cursor: bool,
}

impl TerminalScreen for ScreenRegion<'_> {
    type C = vt100::Cell;

    fn cell(&self, row: u16, col: u16) -> Option<&Self::C> {
        if row >= self.rows || row >= self.source_rows || col >= self.cols {
            return None;
        }
        self.screen.cell(row.saturating_add(self.row_offset), col)
    }

    fn hide_cursor(&self) -> bool {
        if !self.show_cursor || self.screen.hide_cursor() {
            return true;
        }
        let (row, _) = self.screen.cursor_position();
        row < self.row_offset || row >= self.row_offset.saturating_add(self.source_rows)
    }

    fn cursor_position(&self) -> (u16, u16) {
        let (row, col) = self.screen.cursor_position();
        (row.saturating_sub(self.row_offset), col)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ShellScreenLayout {
    output_offset: u16,
    output_source_rows: u16,
    input_offset: u16,
    input_source_rows: u16,
}

#[derive(Clone, Copy)]
struct ShellRegionSpec {
    row_offset: u16,
    rows: u16,
    source_rows: u16,
    cols: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FullShellLayout {
    pub(super) output_area: Rect,
    pub(super) input_area: Rect,
}

pub(super) fn shell_input_height(area: Rect) -> u16 {
    3.min(area.height).max(1)
}

pub(super) fn full_shell_layout(area: Rect) -> FullShellLayout {
    let input_height = shell_input_height(area).min(area.height);
    let output_height = area.height.saturating_sub(input_height);
    let output_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: output_height,
    };
    let input_area = Rect {
        x: area.x,
        y: area.y.saturating_add(output_height),
        width: area.width,
        height: input_height,
    };

    FullShellLayout {
        output_area,
        input_area,
    }
}

pub(super) fn shell_output_band_height(area: Rect) -> u16 {
    if area.height == 0 {
        return 0;
    }
    if area.height <= 3 {
        return area.height;
    }
    SHELL_OUTPUT_BAND_HEIGHT
        .min(area.height.saturating_sub(1))
        .max(3)
}

pub(super) fn render_shell_surfaces(
    f: &mut Frame,
    active_shell_session: Option<uuid::Uuid>,
    shell_sessions: &mut HashMap<uuid::Uuid, ShellSession>,
    output_area: Rect,
    input_area: Rect,
    muted: bool,
) {
    let Some(session_id) = active_shell_session else {
        return;
    };
    let Some(shell) = shell_sessions.get_mut(&session_id) else {
        return;
    };

    let output_rows = output_area.height.saturating_sub(2);
    let input_rows = input_area.height.saturating_sub(2);
    let inner_cols = output_area
        .width
        .min(input_area.width)
        .saturating_sub(2)
        .max(1);
    let total_rows = output_rows.saturating_add(input_rows).max(1);
    shell.resize(inner_cols, total_rows);

    let title = if shell.is_alive() {
        " Shell Output "
    } else {
        " Shell Exited "
    };
    let output_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(if muted { theme().muted } else { theme().accent }))
        .title(title)
        .title_style(
            Style::default()
                .fg(if muted { theme().muted } else { theme().accent })
                .add_modifier(Modifier::BOLD),
        );

    let input_title = if muted {
        " Shell paused "
    } else if shell.is_alive() {
        " Shell | Ctrl+X close "
    } else {
        " Shell exited | Ctrl+X close, ! restarts "
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(if muted { theme().muted } else { theme().accent }))
        .title(input_title)
        .title_style(
            Style::default()
                .fg(if muted { theme().muted } else { theme().accent })
                .add_modifier(Modifier::BOLD),
        );

    if let Some(screen) = shell.screen_snapshot() {
        let screen_layout = shell_screen_layout(&screen, output_rows, input_rows);
        if muted {
            render_muted_shell_region(
                f,
                &screen,
                output_area,
                output_block,
                ShellRegionSpec {
                    row_offset: screen_layout.output_offset,
                    rows: output_rows,
                    source_rows: screen_layout.output_source_rows,
                    cols: inner_cols,
                },
            );
            render_muted_shell_region(
                f,
                &screen,
                input_area,
                input_block,
                ShellRegionSpec {
                    row_offset: screen_layout.input_offset,
                    rows: input_rows,
                    source_rows: screen_layout.input_source_rows,
                    cols: inner_cols,
                },
            );
        } else if !shell.has_output() {
            render_pending_shell_region(f, output_area, output_block);
            f.render_widget(
                Paragraph::new(Text::from(vec![Line::from("")])).block(input_block),
                input_area,
            );
        } else {
            let output_region = ScreenRegion {
                screen: &screen,
                row_offset: screen_layout.output_offset,
                rows: output_rows,
                source_rows: screen_layout.output_source_rows,
                cols: inner_cols,
                show_cursor: cursor_in_region(
                    &screen,
                    screen_layout.output_offset,
                    screen_layout.output_source_rows,
                ),
            };
            let input_region = ScreenRegion {
                screen: &screen,
                row_offset: screen_layout.input_offset,
                rows: input_rows,
                source_rows: screen_layout.input_source_rows,
                cols: inner_cols,
                show_cursor: true,
            };
            f.render_widget(
                PseudoTerminal::new(&output_region).block(output_block),
                output_area,
            );
            f.render_widget(
                PseudoTerminal::new(&input_region).block(input_block),
                input_area,
            );
        }
    } else {
        f.render_widget(
            Paragraph::new(Text::from(vec![Line::from(Span::styled(
                "Shell output unavailable",
                Style::default().fg(theme().error),
            ))]))
            .block(output_block),
            output_area,
        );
        f.render_widget(
            Paragraph::new(Text::from(vec![Line::from("")])).block(input_block),
            input_area,
        );
    }
}

fn shell_screen_layout(
    screen: &vt100::Screen,
    output_rows: u16,
    input_rows: u16,
) -> ShellScreenLayout {
    let (screen_rows, _) = screen.size();
    let Some(last_screen_row) = screen_rows.checked_sub(1) else {
        return ShellScreenLayout {
            output_offset: 0,
            output_source_rows: 0,
            input_offset: 0,
            input_source_rows: 0,
        };
    };

    let cursor_row = screen.cursor_position().0.min(last_screen_row);
    let input_source_rows = input_rows.min(screen_rows);
    let input_offset = cursor_row
        .saturating_add(1)
        .saturating_sub(input_source_rows);
    let output_source_rows = output_rows.min(input_offset);
    let output_offset = input_offset.saturating_sub(output_source_rows);

    ShellScreenLayout {
        output_offset,
        output_source_rows,
        input_offset,
        input_source_rows,
    }
}

fn cursor_in_region(screen: &vt100::Screen, row_offset: u16, rows: u16) -> bool {
    let (row, _) = screen.cursor_position();
    row >= row_offset && row < row_offset.saturating_add(rows)
}

fn render_pending_shell_region(f: &mut Frame, area: Rect, block: Block) {
    f.render_widget(
        Paragraph::new(Text::from(vec![Line::from(Span::styled(
            "Starting shell...",
            Style::default().fg(theme().muted),
        ))]))
        .block(block),
        area,
    );
}

fn render_muted_shell_region(
    f: &mut Frame,
    screen: &vt100::Screen,
    area: Rect,
    block: Block,
    spec: ShellRegionSpec,
) {
    let mut lines: Vec<Line> = screen
        .rows(0, spec.cols)
        .skip(spec.row_offset as usize)
        .take(spec.source_rows as usize)
        .map(|row| Line::from(Span::styled(row, Style::default().fg(theme().muted))))
        .collect();
    while lines.len() < spec.rows as usize {
        lines.push(Line::from(""));
    }
    f.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_layout_uses_top_band_and_compact_input() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 30,
        };

        assert_eq!(shell_input_height(area), 3);
        assert_eq!(shell_output_band_height(area), SHELL_OUTPUT_BAND_HEIGHT);

        let short = Rect { height: 4, ..area };
        assert_eq!(shell_input_height(short), 3);
        assert_eq!(shell_output_band_height(short), 3);
    }

    #[test]
    fn full_shell_layout_gives_remaining_space_to_output() {
        let area = Rect {
            x: 2,
            y: 4,
            width: 100,
            height: 30,
        };

        assert_eq!(
            full_shell_layout(area),
            FullShellLayout {
                output_area: Rect {
                    x: 2,
                    y: 4,
                    width: 100,
                    height: 27,
                },
                input_area: Rect {
                    x: 2,
                    y: 31,
                    width: 100,
                    height: 3,
                },
            }
        );
    }

    #[test]
    fn full_shell_layout_clamps_on_tiny_terminals() {
        let area = Rect {
            x: 1,
            y: 2,
            width: 20,
            height: 2,
        };

        assert_eq!(
            full_shell_layout(area),
            FullShellLayout {
                output_area: Rect {
                    x: 1,
                    y: 2,
                    width: 20,
                    height: 0,
                },
                input_area: Rect {
                    x: 1,
                    y: 2,
                    width: 20,
                    height: 2,
                },
            }
        );
    }

    #[test]
    fn shell_screen_layout_keeps_fresh_prompt_in_input_pane() {
        let parser = vt100::Parser::new(9, 20, 100);
        let screen = parser.screen().clone();

        assert_eq!(
            shell_screen_layout(&screen, 8, 1),
            ShellScreenLayout {
                output_offset: 0,
                output_source_rows: 0,
                input_offset: 0,
                input_source_rows: 1,
            }
        );
    }

    #[test]
    fn shell_screen_layout_splits_output_above_active_prompt() {
        let mut parser = vt100::Parser::new(9, 20, 100);
        parser.process(b"first line\r\nsecond line\r\nPS> ");
        let screen = parser.screen().clone();

        assert_eq!(
            shell_screen_layout(&screen, 8, 1),
            ShellScreenLayout {
                output_offset: 0,
                output_source_rows: 2,
                input_offset: 2,
                input_source_rows: 1,
            }
        );
    }

    #[test]
    fn shell_cursor_is_visible_in_the_region_that_contains_it() {
        let parser = vt100::Parser::new(5, 20, 100);
        let screen = parser.screen().clone();

        assert!(cursor_in_region(&screen, 0, 3));
        assert!(!cursor_in_region(&screen, 3, 2));

        let output_region = ScreenRegion {
            screen: &screen,
            row_offset: 0,
            rows: 3,
            source_rows: 3,
            cols: 20,
            show_cursor: cursor_in_region(&screen, 0, 3),
        };
        let input_region = ScreenRegion {
            screen: &screen,
            row_offset: 3,
            rows: 2,
            source_rows: 2,
            cols: 20,
            show_cursor: true,
        };

        assert!(!output_region.hide_cursor());
        assert!(input_region.hide_cursor());
    }

    #[test]
    fn shell_cursor_moves_to_input_region_for_fresh_prompt() {
        let parser = vt100::Parser::new(5, 20, 100);
        let screen = parser.screen().clone();
        let layout = shell_screen_layout(&screen, 4, 1);

        let output_region = ScreenRegion {
            screen: &screen,
            row_offset: layout.output_offset,
            rows: 4,
            source_rows: layout.output_source_rows,
            cols: 20,
            show_cursor: cursor_in_region(&screen, layout.output_offset, layout.output_source_rows),
        };
        let input_region = ScreenRegion {
            screen: &screen,
            row_offset: layout.input_offset,
            rows: 1,
            source_rows: layout.input_source_rows,
            cols: 20,
            show_cursor: true,
        };

        assert!(output_region.hide_cursor());
        assert!(!input_region.hide_cursor());
        assert_eq!(input_region.cursor_position(), (0, 0));
    }
}
