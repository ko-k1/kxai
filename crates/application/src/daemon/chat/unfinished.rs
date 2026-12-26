//! What a new turn learns of a request that was stopped before its answer
//! (T-494).
//!
//! WHY: live, a question asked after a stopped request had the model carry
//! that request out, since the history held it like an open one; and where
//! the history left it out, "go on" built something nobody had asked for.
//! So the request stays in the conversation, whichever client asks next, and
//! the next turn starts with a note that it is no open task.

use koteli_protocol::{ChatMessage, ChatRole, SessionOutcome, TASK_NOTICE_SOURCE};

use super::session_store::SessionRecord;

/// The note's text.
///
/// WHY "may have changed files": a command the stop ended can have changed
/// some, with no completed call to show for it (ADR-0025 Decision 4).
pub(crate) const NOTE: &str = "Any request above without an answer was stopped before it was \
     finished, and may have changed files by then. It is not an open task: go on with it only if \
     the next message asks for that.";

/// The note for a turn that runs on `history`; none when the last request
/// there was answered.
///
/// WHY from the history alone: it also tells for a request a client put back
/// itself, and for one an `/undo` left last.
pub(crate) fn note(history: &[ChatMessage]) -> Option<ChatMessage> {
    let unanswered = history
        .iter()
        .rev()
        .filter(|message| !is_notice(message))
        .find_map(|message| match message.role {
            ChatRole::Assistant => Some(!message.tool_calls.is_empty()),
            ChatRole::Tool => Some(true),
            // An attached file or a summary asks for nothing itself.
            ChatRole::User if message.is_direct_user_request() => Some(true),
            _ => None,
        })
        .unwrap_or(false);
    // WHY the notices' source: every client shows such a message as a line of
    // koteli's, not as something the user typed, and none takes it for one.
    unanswered.then(|| ChatMessage::user_instruction(NOTE, TASK_NOTICE_SOURCE))
}

/// `replay` without the note its turn began with.
///
/// WHY: the turn that replays it gets a note of its own, and a client
/// compares the stored replay with the prompt it sent.
pub(crate) fn without_note(replay: &mut Vec<ChatMessage>) {
    replay.retain(|message| !(is_notice(message) && message.content == NOTE));
}

/// Put back into `history` what `record` alone holds of its stopped turn:
/// the request, when nothing it did was kept, or the kept work, when the
/// client holds only the request. Whether anything was added; not when the
/// user sends the same request again, nor to another conversation than the
/// record's.
pub(crate) fn restore(
    history: &mut Vec<ChatMessage>,
    record: &SessionRecord,
    asked: &[ChatMessage],
) -> bool {
    let Some(stopped) = &record.failed_turn else {
        return false;
    };
    // WHY not a failed turn's request: what the provider refused, too long
    // a message for one, would then fail every later turn.
    if !matches!(
        record.last_outcome,
        Some(SessionOutcome::Cancelled | SessionOutcome::Interrupted)
    ) {
        return false;
    }
    let held = history.len();
    if stopped.checkpoint_len == stopped.turn_start {
        if stopped.prepared.is_empty()
            || !same(history, &record.messages)
            || same(asked, &stopped.prepared)
        {
            return false;
        }
        history.extend(stopped.prepared.iter().cloned());
        return true;
    }
    let holds_the_request = u64::try_from(held).is_ok_and(|held| held > stopped.turn_start);
    match record.messages.get(..held) {
        Some(kept) if holds_the_request && same(history, kept) => {
            history.extend_from_slice(&record.messages[held..]);
            history.len() > held
        }
        _ => false,
    }
}

fn is_notice(message: &ChatMessage) -> bool {
    message.source.as_deref() == Some(TASK_NOTICE_SOURCE)
}

/// Whether two lists are the same messages.
///
/// WHY not `==`: a client's copy may lack what the wire form left out.
fn same(one: &[ChatMessage], other: &[ChatMessage]) -> bool {
    one.len() == other.len()
        && one.iter().zip(other).all(|(one, other)| {
            one.role == other.role
                && one.content == other.content
                && one.tool_call_id == other.tool_call_id
        })
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{ChatFailedTurn, ToolCall};

    use super::*;

    fn calls() -> ChatMessage {
        ChatMessage {
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "bash".into(),
                args: serde_json::json!({"command": "ls"}),
            }],
            ..ChatMessage::assistant("")
        }
    }

    fn result() -> ChatMessage {
        ChatMessage {
            role: ChatRole::Tool,
            tool_call_id: Some("c1".into()),
            ..ChatMessage::assistant("exit code: 0")
        }
    }

    fn file() -> ChatMessage {
        ChatMessage {
            source: Some("repository_file:a.rs".into()),
            ..ChatMessage::user("fn main() {}")
        }
    }

    fn notice() -> ChatMessage {
        ChatMessage::user_instruction("Task t-1 was resumed.", TASK_NOTICE_SOURCE)
    }

    #[test]
    fn a_note_goes_with_a_history_whose_last_request_has_no_answer() {
        let ask = || ChatMessage::user("raise the rate");
        let answer = || ChatMessage::assistant("done");
        for (history, noted) in [
            (vec![], false),
            (vec![ask(), answer()], false),
            (vec![ask(), calls(), result(), answer()], false),
            (vec![ask(), answer(), notice()], false),
            (vec![file()], false),
            (vec![ask()], true),
            (vec![ask(), answer(), ask()], true),
            (vec![ask(), file()], true),
            (vec![ask(), notice()], true),
            (vec![ask(), calls(), result()], true),
        ] {
            assert_eq!(note(&history).is_some(), noted, "{history:?}");
        }
        let note = note(&[ask()]).unwrap();
        assert!(!note.is_direct_user_request());

        let mut replay = vec![note, notice(), ask()];
        without_note(&mut replay);
        assert_eq!(replay, [notice(), ask()]);
    }

    fn record(messages: Vec<ChatMessage>, start: u64, prepared: Vec<ChatMessage>) -> SessionRecord {
        let mut record = SessionRecord::new("c1".into());
        record.failed_turn = Some(ChatFailedTurn {
            prepared,
            turn_start: start,
            checkpoint_len: messages.len() as u64,
            retry_allowed: true,
        });
        record.messages = messages;
        record.last_outcome = Some(SessionOutcome::Cancelled);
        record
    }

    #[test]
    fn what_only_the_record_holds_of_a_stopped_turn_is_put_back() {
        let earlier = || vec![ChatMessage::user("hi"), ChatMessage::assistant("hello")];
        let ask = || ChatMessage::user("raise the rate");
        let next = [ChatMessage::user("go on")];
        let with = |more: Vec<ChatMessage>| [earlier(), more].concat();

        // Nothing kept: the request is only in the replay.
        let mut dropped = record(earlier(), 2, vec![ask()]);
        let mut history = earlier();
        assert!(restore(&mut history, &dropped, &next));
        assert_eq!(history, with(vec![ask()]));
        // Put back by the client, or sent again, it is not there twice.
        assert!(!restore(&mut history, &dropped, &next));
        assert!(!restore(&mut earlier(), &dropped, &[ask()]));
        // Another conversation than the record's stays as it is.
        let mut other = vec![ChatMessage::user("x"), ChatMessage::assistant("y")];
        assert!(!restore(&mut other, &dropped, &next));
        // One the provider refused would fail the next turn too.
        for outcome in [SessionOutcome::Failed, SessionOutcome::Completed] {
            dropped.last_outcome = Some(outcome);
            assert!(!restore(&mut earlier(), &dropped, &next), "{outcome:?}");
        }

        // Work kept: a client that left the turn's stream at the stop holds
        // the request without it.
        let kept = record(with(vec![ask(), calls(), result()]), 2, Vec::new());
        let mut history = with(vec![ask()]);
        assert!(restore(&mut history, &kept, &next));
        assert_eq!(history, kept.messages);
        assert!(!restore(&mut history, &kept, &next));
        assert!(
            !restore(&mut earlier(), &kept, &next),
            "it was undone there"
        );
    }
}
