//! The jump-to-latest button: while a transcript is scrolled back from its
//! end, `↓ latest` sits at the right of its bottom row, and a click on it
//! (or `Ctrl+End`) goes back to the end and follows new output again. It
//! wears the pinned prompt's colours, the row that jumps the other way.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::markdown::str_display_width;
use crate::theme::theme;

use super::messages::sticky_hover_bg;

const ARROW: &str = " ↓ ";
const LABEL: &str = "latest ";
/// The narrowest transcript the button shows on. WHY: below this it would
/// cover most of the row it sits on.
const MIN_TRANSCRIPT_WIDTH: u16 = 24;
/// The fewest transcript rows the button shows on, so it never takes more
/// than a third of them.
const MIN_TRANSCRIPT_ROWS: u16 = 3;

/// Where the button goes on `transcript`, the rows its entries took, or
/// `None` when it does not show: the transcript is at its end, or too small
/// to spare the cells.
pub(super) fn button_area(transcript: Rect, scrolled_back: bool) -> Option<Rect> {
    if !scrolled_back
        || transcript.width < MIN_TRANSCRIPT_WIDTH
        || transcript.height < MIN_TRANSCRIPT_ROWS
    {
        return None;
    }
    let width = button_width();
    Some(Rect {
        x: transcript.right() - width,
        y: transcript.bottom() - 1,
        width,
        height: 1,
    })
}

fn button_width() -> u16 {
    (str_display_width(ARROW) + str_display_width(LABEL)) as u16
}

/// Draw the button in `area`, lifted while the pointer rests on it.
pub(super) fn render_jump_button(f: &mut Frame, area: Rect, hovered: bool) {
    let bg = if hovered {
        sticky_hover_bg()
    } else {
        theme().user_bg
    };
    let pane = Style::default().bg(bg);
    let line = Line::from(vec![
        Span::styled(ARROW, pane.fg(theme().accent).add_modifier(Modifier::BOLD)),
        Span::styled(LABEL, pane.fg(theme().text)),
    ]);
    f.buffer_mut().set_line(area.x, area.y, &line, area.width);
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::layout::{Position, Rect};

    use super::super::messages::sticky_hover_bg;
    use super::super::tests::{chat, draw_pane};
    use crate::app::{ChatPaneRenderState, TranscriptMode, TranscriptRow};
    use crate::model::chat::{ChatEntry, ChatEntryKind, ChatModel, SidePanel};
    use crate::theme::theme;

    /// The smallest screen a view must fit, and a wide one.
    const SIZES: [(u16, u16); 2] = [(80, 24), (160, 48)];
    const BUTTON: &str = "↓ latest";

    /// A chat whose one answer runs `rows` list rows, without toasts.
    fn answered(rows: usize) -> ChatModel {
        let mut chat = chat();
        chat.notifications.clear();
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: (0..rows)
                .map(|row| format!("- row {row}"))
                .collect::<Vec<_>>()
                .join("\n"),
            action: None,
        });
        chat
    }

    fn draw(
        chat: &mut ChatModel,
        pane: &mut ChatPaneRenderState,
        (width, height): (u16, u16),
    ) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        draw_pane(&mut terminal, chat, pane, Rect::new(0, 0, width, height))
    }

    fn row_text(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    fn shows_button(buffer: &Buffer) -> bool {
        (0..buffer.area.height).any(|y| row_text(buffer, y).contains(BUTTON))
    }

    /// Scroll `chat` back a page from its end, as `PageUp` does.
    fn scrolled_back(size: (u16, u16)) -> (ChatModel, ChatPaneRenderState) {
        let mut chat = answered(200);
        let mut pane = ChatPaneRenderState::default();
        draw(&mut chat, &mut pane, size);
        chat.page_up();
        (chat, pane)
    }

    #[test]
    fn a_scrolled_back_transcript_shows_the_button_at_the_right_of_its_foot() {
        for size in SIZES {
            let mut chat = answered(200);
            let mut pane = ChatPaneRenderState::default();
            let at_end = draw(&mut chat, &mut pane, size);
            assert_eq!(pane.jump_latest_area, None, "{size:?}: at the end");
            assert!(!shows_button(&at_end), "{size:?}");

            chat.page_up();
            let back = draw(&mut chat, &mut pane, size);
            let button = pane.jump_latest_area.expect("scrolled back");
            let transcript = pane.transcript.area;
            assert_eq!(button.y, transcript.bottom() - 1, "{size:?}: its foot");
            assert_eq!(button.right(), transcript.right(), "{size:?}: its right");
            let cells: String = (button.left()..button.right())
                .map(|x| back[(x, button.y)].symbol())
                .collect();
            assert_eq!(
                cells.trim(),
                BUTTON,
                "{size:?}: {:?}",
                row_text(&back, button.y)
            );
            assert_eq!(
                back[(button.x, button.y)].bg,
                theme().user_bg,
                "{size:?}: the pinned prompt's colours"
            );
            assert_eq!(
                back[(button.x + 1, button.y)].fg,
                theme().accent,
                "{size:?}: its arrow"
            );
        }
    }

    #[test]
    fn the_button_stays_away_where_there_is_nothing_to_jump_to_or_no_room() {
        for size in SIZES {
            // Nothing to scroll: the end is in view.
            let mut chat = answered(3);
            chat.auto_scroll = false;
            let mut pane = ChatPaneRenderState::default();
            assert!(!shows_button(&draw(&mut chat, &mut pane, size)));
            assert_eq!(pane.jump_latest_area, None, "{size:?}");

            // Transcript mode moves its own cursor row to the bottom (`G`).
            let (mut chat, mut pane) = scrolled_back(size);
            pane.transcript_mode = Some(TranscriptMode {
                cursor: TranscriptRow::default(),
                mark: None,
                reveal: false,
            });
            assert!(!shows_button(&draw(&mut chat, &mut pane, size)), "{size:?}");
            assert_eq!(pane.jump_latest_area, None, "{size:?}: transcript mode");

            // The `/btw` panel covers that corner.
            let (mut chat, mut pane) = scrolled_back(size);
            chat.side_panel = Some(SidePanel::default());
            assert!(!shows_button(&draw(&mut chat, &mut pane, size)), "{size:?}");
            assert_eq!(pane.jump_latest_area, None, "{size:?}: /btw");

            // An open overlay covers the transcript.
            let (mut chat, mut pane) = scrolled_back(size);
            chat.show_help = true;
            draw(&mut chat, &mut pane, size);
            assert_eq!(pane.jump_latest_area, None, "{size:?}: help");
        }

        // Too narrow to spare the cells.
        let narrow = (24, 24);
        let (mut chat, mut pane) = scrolled_back(narrow);
        assert!(!shows_button(&draw(&mut chat, &mut pane, narrow)));
        assert_eq!(pane.jump_latest_area, None, "{narrow:?}");
    }

    #[test]
    fn the_button_lifts_while_the_pointer_rests_on_it() {
        let size = SIZES[0];
        let (mut chat, mut pane) = scrolled_back(size);
        draw(&mut chat, &mut pane, size);
        let button = pane.jump_latest_area.expect("scrolled back");

        pane.hovered_position = Some(Position::new(button.x - 1, button.y));
        let beside = draw(&mut chat, &mut pane, size);
        assert_eq!(beside[(button.x, button.y)].bg, theme().user_bg);

        pane.hovered_position = Some(Position::new(button.x + 3, button.y));
        let on = draw(&mut chat, &mut pane, size);
        assert_eq!(on[(button.x, button.y)].bg, sticky_hover_bg());
        assert_eq!(on[(button.right() - 1, button.y)].bg, sticky_hover_bg());
    }

    #[test]
    fn showing_and_leaving_the_button_repaints_cleanly_on_both_kinds_of_terminal() {
        use crate::runtime::terminal_model::{Replay, TerminalWidths};

        for (width, height) in SIZES {
            let area = Rect::new(0, 0, width, height);
            let mut chat = answered(200);
            let mut pane = ChatPaneRenderState::default();
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut replays = [TerminalWidths::PerCluster, TerminalWidths::PerCodePoint]
                .map(|widths| (widths, Replay::new(area, widths)));
            let mut check = |frame: &Buffer, step: &str| {
                for (widths, replay) in &mut replays {
                    let shown = replay.draw(frame);
                    assert_eq!(
                        shown.rows(),
                        shown.expected_rows(frame),
                        "{widths:?} {step} at {width}x{height}"
                    );
                }
            };

            // WHY a transcript first: a diff from a blank screen hides cells
            // a leaving button leaves behind.
            let frame = draw_pane(&mut terminal, &mut chat, &mut pane, area);
            check(&frame, "at the end");
            chat.page_up();
            let frame = draw_pane(&mut terminal, &mut chat, &mut pane, area);
            assert!(shows_button(&frame));
            check(&frame, "scrolled back");
            chat.scroll_up();
            let frame = draw_pane(&mut terminal, &mut chat, &mut pane, area);
            check(&frame, "further back");
            chat.jump_to_latest();
            let frame = draw_pane(&mut terminal, &mut chat, &mut pane, area);
            assert!(!shows_button(&frame));
            check(&frame, "back at the end");
        }
    }
}
