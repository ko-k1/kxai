//! What of a conversation a request carries once it is too long for the
//! model's context window (T-506).
//!
//! WHY: a turn that filled the window failed, and "go on" sent the same
//! messages and failed again, so the session was stuck (live on LM Studio).
//! A reference harness makes room and goes on: opencode and Claude Code leave
//! old tool output out, Codex drops the oldest items.
//!
//! INVARIANT: only the request is shortened. The conversation keeps every
//! message, so the session, its undo, and a later compaction see it whole.

use std::borrow::Cow;

use koteli_shared::context::estimate_tokens;

use super::message_bytes;
use crate::model::COMPACTED_HISTORY;
use crate::tool::{ChatMessage, ChatRole};

/// The start of the note a `write_file` call's content is sent as once it is
/// left out. `write_file` refuses content that is only such a note.
pub const WRITTEN_STUB_PREFIX: &str = "[written: ";

const LEFT_OUT: &str =
    "[output left out to fit the context window; call the tool again if you need it]";
const STEPS_LEFT_OUT: &str = "[Earlier tool calls and their results are left out here, to fit the \
                              context window. What they changed is still in place.]";
const TURNS_LEFT_OUT: &str = "[Earlier turns of this conversation are left out here, to fit the \
                              context window. Ask the user if you need something from them.]";

/// Text shorter than this is sent whole: its note saves nothing.
const WORTH_LEAVING_OUT: usize = 200;
/// The least a newest tool result is cut to, in bytes.
const LEAST_RESULT_BYTES: usize = 500;

/// The part of a conversation one run's requests carry.
#[derive(Debug, Default, PartialEq)]
pub(super) struct ContextFit {
    /// Messages before this one are sent without their tool output.
    emptied: usize,
    /// Tool calls and their results before this message are not sent.
    steps: usize,
    /// Messages before this one, whole earlier turns, are not sent, but for
    /// the summary of a compaction.
    dropped: usize,
    /// Tool results before `.0` are sent with at most `.1` bytes each.
    cut: Option<(usize, usize)>,
    /// The window as the provider's refusals show it, in estimated tokens.
    learned: Option<u64>,
}

impl ContextFit {
    /// The window to fit: `configured`, or a smaller one a refusal showed.
    pub(super) fn window(&self, configured: Option<u64>) -> Option<u64> {
        match (configured.filter(|window| *window > 0), self.learned) {
            (Some(configured), Some(learned)) => Some(configured.min(learned)),
            (configured, learned) => configured.or(learned),
        }
    }

    /// The messages to send of `messages`.
    pub(super) fn sent<'a>(&self, messages: &'a [ChatMessage]) -> Cow<'a, [ChatMessage]> {
        if *self == Self::default() {
            return Cow::Borrowed(messages);
        }
        let mut sent = Vec::with_capacity(messages.len() + 2);
        let mut noted_turns = self.dropped == 0;
        let mut skipped_step = false;
        for (index, message) in messages.iter().enumerate() {
            if index < self.dropped && !is_summary(message) {
                continue;
            }
            if index >= self.dropped && !noted_turns {
                sent.push(ChatMessage::user(TURNS_LEFT_OUT));
                noted_turns = true;
            }
            if index < self.steps && is_step(message) {
                skipped_step = true;
                continue;
            }
            if index >= self.steps && skipped_step {
                sent.push(ChatMessage::user(STEPS_LEFT_OUT));
                skipped_step = false;
            }
            sent.push(self.sent_message(index, message));
        }
        Cow::Owned(sent)
    }

    fn sent_message(&self, index: usize, message: &ChatMessage) -> ChatMessage {
        if index < self.emptied {
            return emptied(message);
        }
        match self.cut {
            Some((before, most)) if index < before && message.role == ChatRole::Tool => {
                cut_result(message, most)
            }
            _ => message.clone(),
        }
    }

    /// The estimated tokens of a request for `messages` whose system prompt
    /// and tools take `fixed` bytes.
    pub(super) fn tokens(&self, messages: &[ChatMessage], fixed: usize) -> u64 {
        estimate_tokens(self.bytes(messages, fixed))
    }

    fn bytes(&self, messages: &[ChatMessage], fixed: usize) -> usize {
        self.sent(messages)
            .iter()
            .map(message_bytes)
            .sum::<usize>()
            .saturating_add(fixed)
    }

    /// Leave out what it takes to bring the request to `target` tokens,
    /// oldest first: tool output the model has already answered; then, only
    /// while the request is over `most`, the middle of its newest results,
    /// earlier tool calls, and whole earlier turns. Whether the request is
    /// now within `most`.
    ///
    /// WHY to `target` and not just below `most`: what is left out changes
    /// the start of the request, which the provider then reads afresh, so it
    /// must not change on every call.
    pub(super) fn tighten(
        &mut self,
        messages: &[ChatMessage],
        fixed: usize,
        target: u64,
        most: u64,
    ) -> bool {
        let bytes_of =
            |tokens: u64| usize::try_from(tokens.saturating_mul(4)).unwrap_or(usize::MAX);
        let (target, most) = (bytes_of(target), bytes_of(most));
        // The last reply and what followed it: the model has not answered
        // these results yet.
        let newest = messages
            .iter()
            .rposition(|message| message.role == ChatRole::Assistant)
            .unwrap_or(0);
        let mut bytes = self.bytes(messages, fixed);
        while bytes > target && self.emptied < newest {
            let message = &messages[self.emptied];
            let left_out =
                self.emptied < self.dropped || (self.emptied < self.steps && is_step(message));
            if !left_out {
                let before = message_bytes(&self.sent_message(self.emptied, message));
                bytes = (bytes + message_bytes(&emptied(message))).saturating_sub(before);
            }
            self.emptied += 1;
        }
        if bytes > most {
            self.cut_newest(messages, newest, fixed, target / 2, target / 2);
            bytes = self.bytes(messages, fixed);
        }
        if bytes > most {
            // WHY before whole turns: "go on" needs what the user asked for
            // and what the model answered more than how it got there.
            let mut next = self.steps;
            while next < newest && (bytes > target || messages[next].role == ChatRole::Tool) {
                let message = &messages[next];
                if next >= self.dropped && is_step(message) {
                    bytes = bytes.saturating_sub(message_bytes(&self.sent_message(next, message)));
                }
                next += 1;
            }
            self.steps = next;
            bytes = self.bytes(messages, fixed);
        }
        if bytes > most {
            let turns = messages.iter().enumerate().skip(self.dropped + 1);
            let starts = turns.filter(|(_, message)| message.is_direct_user_request());
            let mut from = self.dropped;
            for (start, _) in starts {
                bytes = messages[from..start]
                    .iter()
                    .filter(|message| !is_summary(message) && !is_step(message))
                    .map(message_bytes)
                    .fold(bytes, usize::saturating_sub);
                from = start;
                if bytes <= target {
                    break;
                }
            }
            self.dropped = from;
            bytes = self.bytes(messages, fixed);
        }
        if bytes > most {
            let results: usize = messages
                .iter()
                .enumerate()
                .skip(newest)
                .filter(|(_, message)| message.role == ChatRole::Tool)
                .map(|(index, message)| message_bytes(&self.sent_message(index, message)))
                .sum();
            let room = most.saturating_sub(bytes.saturating_sub(results));
            self.cut_newest(messages, newest, fixed, room, most);
            bytes = self.bytes(messages, fixed);
        }
        bytes <= most
    }

    /// Cut the results from `newest` on to an equal share of `room` bytes,
    /// when they take more, and again while the request is over `most`.
    fn cut_newest(
        &mut self,
        messages: &[ChatMessage],
        newest: usize,
        fixed: usize,
        room: usize,
        most: usize,
    ) {
        let results: Vec<usize> = newest_results(messages, newest)
            .map(message_bytes)
            .collect();
        if results.is_empty() || results.iter().sum::<usize>() <= room {
            return;
        }
        let mut share = (room / results.len()).max(LEAST_RESULT_BYTES);
        loop {
            self.cut = Some((messages.len(), share));
            // WHY measured again: text sent as JSON takes more bytes than it
            // has, a line break two.
            if share == LEAST_RESULT_BYTES
                || self.bytes(messages, fixed) <= most
                || newest_results(messages, newest)
                    .map(|message| message_bytes(&cut_result(message, share)))
                    .sum::<usize>()
                    <= room
            {
                return;
            }
            share = (share * 3 / 4).max(LEAST_RESULT_BYTES);
        }
    }

    /// Take a provider's refusal of a request of `sent` estimated tokens,
    /// which it counted as `counted` against `window` (0: it did not say).
    ///
    /// WHY scaled: the refusal counts the model's own tokens, and koteli
    /// plans with an estimate; what fits is the same share of both.
    pub(super) fn refused(&mut self, sent: u64, counted: u64, window: u64) {
        let learned = if counted > window && window > 0 {
            u64::try_from(u128::from(window) * u128::from(sent) / u128::from(counted))
                .unwrap_or(sent)
        } else {
            sent.saturating_mul(9) / 10
        };
        self.learned = Some(self.learned.map_or(learned, |known| known.min(learned)));
    }
}

/// Whether `message` is a tool call or a tool's result.
fn is_step(message: &ChatMessage) -> bool {
    message.role == ChatRole::Tool || !message.tool_calls.is_empty()
}

fn is_summary(message: &ChatMessage) -> bool {
    message.source.as_deref() == Some(COMPACTED_HISTORY)
}

fn newest_results(messages: &[ChatMessage], newest: usize) -> impl Iterator<Item = &ChatMessage> {
    messages[newest..]
        .iter()
        .filter(|message| message.role == ChatRole::Tool)
}

/// `message` without its tool output, or without the files it wrote.
fn emptied(message: &ChatMessage) -> ChatMessage {
    let mut message = message.clone();
    if message.role == ChatRole::Tool && message.content.len() > WORTH_LEAVING_OUT {
        message.content = LEFT_OUT.to_owned();
    }
    for call in &mut message.tool_calls {
        if call.name != "write_file" {
            continue;
        }
        let text = |key: &str| call.args.get(key).and_then(|value| value.as_str());
        let (Some(content), Some(path)) = (text("content"), text("path")) else {
            continue;
        };
        if content.len() > WORTH_LEAVING_OUT && !content.starts_with(WRITTEN_STUB_PREFIX) {
            let note = format!(
                "{WRITTEN_STUB_PREFIX}{} lines to {path}; read_file shows its current text]",
                content.lines().count()
            );
            call.args["content"] = serde_json::Value::String(note);
        }
    }
    message
}

/// `message` with its middle left out when it is longer than `most` bytes.
///
/// WHY both ends: a command's error stands at its end, a file's names at its
/// start.
fn cut_result(message: &ChatMessage, most: usize) -> ChatMessage {
    let text = &message.content;
    if text.len() <= most {
        return message.clone();
    }
    let head = text.floor_char_boundary(most / 2);
    let tail = text.ceil_char_boundary(text.len() - most / 2);
    let mut message = message.clone();
    message.content = format!(
        "{}\n[{} characters left out to fit the context window; ask for a smaller part]\n{}",
        &text[..head],
        text[head..tail].chars().count(),
        &text[tail..]
    );
    message
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::tool::ToolCall;

    fn call(id: &str, name: &str, args: serde_json::Value) -> ChatMessage {
        ChatMessage::assistant_with_tool_calls(
            "",
            vec![ToolCall {
                id: id.into(),
                name: name.into(),
                args,
            }],
        )
    }

    /// One turn of `reads` reads, each of 4,000 bytes, none answered in text.
    fn reads(reads: usize) -> Vec<ChatMessage> {
        let mut messages = vec![ChatMessage::user("read everything")];
        for index in 0..reads {
            let id = format!("c{index}");
            messages.push(call(&id, "read_file", json!({"path": format!("f{index}")})));
            messages.push(ChatMessage::tool(&id, "x".repeat(4_000)));
        }
        messages
    }

    #[test]
    fn older_tool_output_is_left_out_first_and_the_newest_stays_whole() {
        let messages = reads(5);
        let mut fit = ContextFit::default();
        assert!(fit.tighten(&messages, 0, 2_500, 5_000));

        let sent = fit.sent(&messages);
        assert_eq!(sent.len(), messages.len(), "no message is missing");
        assert_eq!(sent[2].content, LEFT_OUT);
        assert_eq!(sent[10].content.len(), 4_000, "the unanswered result");
        assert_eq!(sent[8].content.len(), 4_000, "no more than needed");
        assert!(fit.tokens(&messages, 0) <= 2_500);
    }

    #[test]
    fn a_newest_result_larger_than_the_window_keeps_both_its_ends() {
        let mut messages = reads(1);
        messages[2].content = format!("first{}last", "é\n".repeat(20_000));
        let mut fit = ContextFit::default();
        assert!(fit.tighten(&messages, 400, 1_000, 2_000));

        let sent = fit.sent(&messages);
        assert!(sent[2].content.starts_with("first"));
        assert!(sent[2].content.ends_with("last"));
        assert!(sent[2].content.contains("characters left out"));
        assert!(fit.tokens(&messages, 400) <= 2_000);

        // A later result is no part of that cut.
        messages.push(call("c1", "read_file", json!({"path": "g"})));
        messages.push(ChatMessage::tool("c1", "y".repeat(3_000)));
        assert_eq!(fit.sent(&messages)[4].content.len(), 3_000);
    }

    #[test]
    fn whole_earlier_turns_go_only_when_tool_output_is_not_enough() {
        let mut messages = Vec::new();
        for turn in 0..4 {
            messages.push(ChatMessage::user(format!("chapter {turn}")));
            messages.push(ChatMessage::assistant("w".repeat(4_000)));
        }
        messages.push(ChatMessage::user("chapter 4"));
        let mut fit = ContextFit::default();
        assert!(fit.tighten(&messages, 0, 2_500, 3_500));

        let sent = fit.sent(&messages);
        assert_eq!(sent[0].content, TURNS_LEFT_OUT);
        assert_eq!(sent[1].content, "chapter 2", "a cut is at a turn's start");
        assert_eq!(sent.last().unwrap().content, "chapter 4");

        // Within the window nothing of the user's or the model's text goes.
        let mut roomy = ContextFit::default();
        assert!(roomy.tighten(&messages, 0, 2_500, 5_000));
        assert_eq!(roomy.sent(&messages).len(), messages.len());
    }

    /// Live, 50 short calls filled a small window by themselves, and "go on"
    /// after them reached the model without the request it was about.
    #[test]
    fn earlier_calls_go_before_what_the_user_asked_and_was_answered() {
        let mut messages = vec![ChatMessage::user("earlier"), ChatMessage::assistant("text")];
        messages.extend(reads(100));
        messages.push(ChatMessage::user("go on"));
        let mut fit = ContextFit::default();
        assert!(fit.tighten(&messages, 0, 1_500, 3_000));

        let sent = fit.sent(&messages);
        let texts: Vec<&str> = sent[..4].iter().map(|m| m.content.as_str()).collect();
        assert_eq!(
            texts,
            ["earlier", "text", "read everything", STEPS_LEFT_OUT]
        );
        assert_eq!(sent.last().unwrap().content, "go on");
        // Each call sent has its result, and each result its call.
        let steps = &sent[4..sent.len() - 1];
        assert!(!steps.is_empty());
        for pair in steps.chunks(2) {
            assert_eq!(
                Some(&pair[0].tool_calls[0].id),
                pair[1].tool_call_id.as_ref()
            );
        }
    }

    #[test]
    fn a_compactions_summary_stays_when_the_turns_after_it_go() {
        let mut messages = vec![ChatMessage::compacted("the goal")];
        for turn in 0..4 {
            messages.push(ChatMessage::user(format!("chapter {turn}")));
            messages.push(ChatMessage::assistant("w".repeat(4_000)));
        }
        messages.push(ChatMessage::user("chapter 4"));
        let mut fit = ContextFit::default();
        assert!(fit.tighten(&messages, 0, 100, 500));
        let sent = fit.sent(&messages);
        let texts: Vec<&str> = sent.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(texts, ["the goal", TURNS_LEFT_OUT, "chapter 4"]);
    }

    #[test]
    fn a_turn_whose_own_text_fills_the_window_does_not_fit() {
        let messages = vec![ChatMessage::user("u".repeat(40_000))];
        assert!(!ContextFit::default().tighten(&messages, 0, 1_000, 2_000));
    }

    #[test]
    fn a_written_file_is_sent_as_the_note_write_file_refuses() {
        let messages = vec![
            ChatMessage::user("write"),
            call(
                "c0",
                "write_file",
                json!({"path": "a.txt", "content": "line\n".repeat(1_000)}),
            ),
            ChatMessage::tool("c0", "wrote"),
            ChatMessage::assistant("done"),
            ChatMessage::user("next"),
        ];
        let mut fit = ContextFit::default();
        assert!(fit.tighten(&messages, 0, 200, 500));
        assert_eq!(
            fit.sent(&messages)[1].tool_calls[0].args["content"],
            "[written: 1000 lines to a.txt; read_file shows its current text]"
        );
    }

    #[test]
    fn a_refusal_sets_the_window_in_estimated_tokens() {
        let mut fit = ContextFit::default();
        fit.refused(9_000, 12_000, 8_000);
        assert_eq!(fit.window(None), Some(6_000));
        assert_eq!(fit.window(Some(200_000)), Some(6_000));
        // One without numbers says only that this was too long.
        fit.refused(5_000, 0, 0);
        assert_eq!(fit.window(None), Some(4_500));
    }
}
