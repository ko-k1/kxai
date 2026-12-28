//! The queued strip: messages typed while a turn runs wait above the
//! composer, one muted row each. One sent into the running turn reads
//! `steering` until the turn takes it in; one waiting for the next turn
//! reads `queued`. The oldest is on top; the newest waiting one, which Up
//! takes back to edit, carries the hint. The message a running compaction
//! holds back stands above them all: it is sent first, and stays put.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::markdown::{ellipsize, str_display_width};
use crate::model::chat::ChatModel;
use crate::theme::theme;

/// Rows the strip takes at most; past them the middle messages fold into
/// one "+N more" row.
const MAX_ROWS: usize = 3;
const QUEUED: &str = "↳ queued  ";
const STEERING: &str = "↳ steering  ";
const EDIT_HINT: &str = "↑ edit";

/// Rows the strip needs: none without a waiting message.
pub(super) fn queue_strip_height(chat: &ChatModel) -> u16 {
    let held = usize::from(chat.held_prompt().is_some());
    (held + chat.queued_messages().len()).min(MAX_ROWS) as u16
}

#[derive(Clone, Copy)]
struct StripMessage<'a> {
    label: &'static str,
    text: &'a str,
    hint: bool,
}

enum StripRow<'a> {
    Message(StripMessage<'a>),
    More(usize),
}

pub(super) fn render_queue_strip(f: &mut Frame, chat: &ChatModel, area: Rect) {
    let queued = chat.queued_messages();
    // WHY the newest waiting one: Up takes it back; one sent into the turn
    // stays where it is.
    let editable = queued.iter().rposition(|message| !message.is_steering());
    let held = chat.held_prompt().map(|text| StripMessage {
        label: QUEUED,
        text,
        hint: false,
    });
    let messages: Vec<StripMessage> = held
        .into_iter()
        .chain(
            queued
                .iter()
                .enumerate()
                .map(|(index, message)| StripMessage {
                    label: if message.is_steering() {
                        STEERING
                    } else {
                        QUEUED
                    },
                    text: &message.input,
                    hint: Some(index) == editable,
                }),
        )
        .collect();
    let rows: Vec<StripRow> = match messages.as_slice() {
        [] => return,
        [first, middle @ .., last] if messages.len() > MAX_ROWS => vec![
            StripRow::Message(*first),
            StripRow::More(middle.len()),
            StripRow::Message(*last),
        ],
        all => all.iter().copied().map(StripRow::Message).collect(),
    };
    let width = area.width as usize;
    let lines: Vec<Line> = rows
        .into_iter()
        .map(|row| match row {
            StripRow::Message(message) => message_line(message, width),
            StripRow::More(count) => Line::from(Span::styled(
                format!("{}+{count} more", " ".repeat(str_display_width(QUEUED))),
                Style::default().fg(theme().muted),
            )),
        })
        .collect();
    f.render_widget(Paragraph::new(lines), area);
}

/// `↳ queued  <the message on one line>  ↑ edit`, or `↳ steering  …` for
/// one sent into the turn, cut to `width`.
fn message_line(message: StripMessage<'_>, width: usize) -> Line<'static> {
    let StripMessage { label, text, hint } = message;
    let muted = Style::default().fg(theme().muted);
    let hint_text = if hint { EDIT_HINT } else { "" };
    let hint_width = str_display_width(hint_text);
    // WHY a gap of two only with a hint: it parts the message from it.
    let reserved = str_display_width(label) + hint_width + if hint { 2 } else { 0 };
    let room = width.saturating_sub(reserved);
    // WHY one line: the strip is a reminder; the whole message comes back
    // into the composer to be read and edited.
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = ellipsize(&flat, room);
    let pad =
        width.saturating_sub(str_display_width(label) + str_display_width(&text) + hint_width);
    let mut spans = vec![
        Span::styled(label, muted),
        Span::styled(text, Style::default().fg(theme().muted_light)),
    ];
    if hint {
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

    /// T-521: the message a compaction holds back is sent first, and Up
    /// cannot take it back.
    #[test]
    fn the_message_a_compaction_holds_stands_first_without_the_edit_hint() {
        let mut chat = chat_with(&[]);
        chat.begin_compacting(None);
        assert_eq!(queue_strip_height(&chat), 0, "/compact holds none");
        chat.hold_while_compacting("the last\nstep".into());
        assert_eq!(strip(&chat, 40), ["↳ queued  the last step"]);

        for message in ["one", "two", "three"] {
            chat.input = message.into();
            chat.queue_input();
        }
        assert_eq!(
            strip(&chat, 40),
            [
                "↳ queued  the last step",
                "          +2 more",
                "↳ queued  three                   ↑ edit",
            ]
        );
        chat.end_compacting();
        assert_eq!(strip(&chat, 40).len(), 3);
        assert!(strip(&chat, 40)[0].contains("one"));
    }

    #[test]
    fn a_message_sent_into_the_turn_reads_steering_and_up_edits_the_waiting_one() {
        let mut chat = chat_with(&["waiting"]);
        chat.input = "sent into the turn".into();
        chat.queue_input();
        chat.mark_newest_steering();
        assert_eq!(
            strip(&chat, 40),
            [
                "↳ queued  waiting                 ↑ edit",
                "↳ steering  sent into the turn",
            ]
        );

        let mut alone = chat_with(&["only this"]);
        alone.mark_newest_steering();
        assert_eq!(
            strip(&alone, 40),
            ["↳ steering  only this"],
            "nothing to edit"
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
