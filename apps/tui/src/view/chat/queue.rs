//! The queued strip: messages typed while a turn runs wait above the
//! composer, one muted row each, until their turn comes. The oldest, sent
//! next, is on top; the newest, which Up takes back to edit, is at the
//! bottom, next to the composer, and carries the hint.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::markdown::{ellipsize, str_display_width};
use crate::model::chat::{ChatModel, QueuedMessage};
use crate::theme::theme;

/// Rows the strip takes at most; past them the middle messages fold into
/// one "+N more" row.
const MAX_ROWS: usize = 3;
const LABEL: &str = "↳ queued  ";
const EDIT_HINT: &str = "↑ edit";

/// Rows the strip needs: none without a queue.
pub(super) fn queue_strip_height(chat: &ChatModel) -> u16 {
    chat.queued_messages().len().min(MAX_ROWS) as u16
}

enum StripRow<'a> {
    Message {
        message: &'a QueuedMessage,
        newest: bool,
    },
    More(usize),
}

pub(super) fn render_queue_strip(f: &mut Frame, chat: &ChatModel, area: Rect) {
    let queued = chat.queued_messages();
    let Some(newest) = queued.back() else {
        return;
    };
    let rows: Vec<StripRow> = if queued.len() <= MAX_ROWS {
        queued
            .iter()
            .enumerate()
            .map(|(index, message)| StripRow::Message {
                message,
                newest: index + 1 == queued.len(),
            })
            .collect()
    } else {
        vec![
            StripRow::Message {
                message: &queued[0],
                newest: false,
            },
            StripRow::More(queued.len() - 2),
            StripRow::Message {
                message: newest,
                newest: true,
            },
        ]
    };
    let width = area.width as usize;
    let lines: Vec<Line> = rows
        .into_iter()
        .map(|row| match row {
            StripRow::Message { message, newest } => message_line(message, newest, width),
            StripRow::More(count) => Line::from(Span::styled(
                format!("{}+{count} more", " ".repeat(str_display_width(LABEL))),
                Style::default().fg(theme().muted),
            )),
        })
        .collect();
    f.render_widget(Paragraph::new(lines), area);
}

/// `↳ queued  <the message on one line>  ↑ edit`, cut to `width`.
fn message_line(message: &QueuedMessage, newest: bool, width: usize) -> Line<'static> {
    let muted = Style::default().fg(theme().muted);
    let hint = if newest { EDIT_HINT } else { "" };
    let hint_width = str_display_width(hint);
    // WHY a gap of two only with a hint: it parts the message from it.
    let reserved = str_display_width(LABEL) + hint_width + if newest { 2 } else { 0 };
    let room = width.saturating_sub(reserved);
    // WHY one line: the strip is a reminder; the whole message comes back
    // into the composer to be read and edited.
    let flat = message
        .input
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let text = ellipsize(&flat, room);
    let pad =
        width.saturating_sub(str_display_width(LABEL) + str_display_width(&text) + hint_width);
    let mut spans = vec![
        Span::styled(LABEL, muted),
        Span::styled(text, Style::default().fg(theme().muted_light)),
    ];
    if newest {
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::styled(EDIT_HINT, muted));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::chat::ChatModel;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn chat_with(queued: &[&str]) -> ChatModel {
        let mut chat = crate::view::chat::tests::chat();
        for message in queued {
            chat.input = (*message).into();
            chat.queue_input();
        }
        chat
    }

    fn strip(chat: &ChatModel, width: u16) -> Vec<String> {
        let height = queue_strip_height(chat);
        let mut terminal = Terminal::new(TestBackend::new(width, height.max(1))).unwrap();
        terminal
            .draw(|f| render_queue_strip(f, chat, Rect::new(0, 0, width, height)))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn no_queue_takes_no_rows() {
        assert_eq!(queue_strip_height(&chat_with(&[])), 0);
    }

    #[test]
    fn each_message_takes_a_row_and_the_newest_says_up_edits_it() {
        let chat = chat_with(&["run the tests", "then fix\n\n  them"]);
        assert_eq!(
            strip(&chat, 40),
            [
                "↳ queued  run the tests",
                "↳ queued  then fix them           ↑ edit",
            ]
        );
    }

    #[test]
    fn a_long_message_is_cut_short_of_the_hint() {
        let chat = chat_with(&["a message far longer than the strip has room for"]);
        assert_eq!(strip(&chat, 30), ["↳ queued  a message f…  ↑ edit"]);
    }

    #[test]
    fn past_three_the_middle_folds_into_a_count() {
        let chat = chat_with(&["one", "two", "three", "four", "five"]);
        assert_eq!(queue_strip_height(&chat), 3);
        assert_eq!(
            strip(&chat, 30),
            [
                "↳ queued  one",
                "          +3 more",
                "↳ queued  five          ↑ edit",
            ]
        );
    }

    #[test]
    fn the_strip_is_muted() {
        let chat = chat_with(&["quiet"]);
        let mut terminal = Terminal::new(TestBackend::new(30, 1)).unwrap();
        terminal
            .draw(|f| render_queue_strip(f, &chat, Rect::new(0, 0, 30, 1)))
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].fg, theme().muted, "the label");
        assert_eq!(buffer[(10, 0)].fg, theme().muted_light, "the message");
        assert_eq!(buffer[(29, 0)].fg, theme().muted, "the hint");
    }
}
