//! A `read_file` result that a later read returns again is re-sent as one line.
//!
//! WHY: every tool result stays in the conversation and is billed again on
//! each later turn; with a large target read in ranges, the re-sent results
//! were 62–82% of an attempt's tokens (I-029 S1,
//! [design](../../../../docs/agents/worker-agent.md#read-chains-and-re-sent-tool-results-design)).
//! Only a result whose lines a later successful read of the same file
//! returns is shortened, so the model loses no text it could still see.

use koteli_core::tool::{ChatMessage, ChatRole};
use koteli_shared::text_window::LineWindow;

/// The start of every stub, so a stub is never shortened again.
const STUB_PREFIX: &str = "[superseded: read_file ";

/// One `read_file` call: the file and the lines it asked for.
struct Read {
    call_id: String,
    path: String,
    first: usize,
    last: usize,
}

/// Replace each `read_file` result that a later successful read of the same
/// file covers with a one-line stub; returns how many it replaced.
pub(super) fn stub_superseded_reads(messages: &mut [ChatMessage]) -> usize {
    // Reads in call order, kept only once their result is in and succeeded.
    let mut reads: Vec<Read> = Vec::new();
    for message in messages.iter() {
        for call in &message.tool_calls {
            if call.name != "read_file" {
                continue;
            }
            let Some(path) = call.args.get("path").and_then(|value| value.as_str()) else {
                continue;
            };
            let window = LineWindow::new(
                call.args.get("offset").and_then(|value| value.as_u64()),
                call.args.get("limit").and_then(|value| value.as_u64()),
            );
            reads.push(Read {
                call_id: call.id.clone(),
                path: path.trim_start_matches("./").to_string(),
                first: window.offset(),
                last: window.offset() + window.limit() - 1,
            });
        }
    }
    // INVARIANT: a call id must name one call, or its results cannot be
    // told apart and the newest could be shortened; such reads are left
    // whole and never cover.
    let unique = |call_id: &str| reads.iter().filter(|read| read.call_id == call_id).count() == 1;
    // INVARIANT: a read covers only with a result that is not an error; a
    // stub never covers, since its text is gone.
    let returned = |call_id: &str| {
        messages.iter().any(|message| {
            message.role == ChatRole::Tool
                && message.tool_call_id.as_deref() == Some(call_id)
                && !message.content.starts_with("error: ")
                && !message.content.starts_with(STUB_PREFIX)
        })
    };
    let covered: Vec<(String, String)> = reads
        .iter()
        .enumerate()
        .filter(|(index, read)| {
            unique(&read.call_id)
                && reads[index + 1..].iter().any(|later| {
                    unique(&later.call_id)
                        && later.path == read.path
                        && later.first <= read.first
                        && later.last >= read.last
                        && returned(&later.call_id)
                })
        })
        .map(|(_, read)| {
            (
                read.call_id.clone(),
                format!(
                    "{STUB_PREFIX}{} lines {}-{}: a later read_file result shows these lines again]",
                    read.path, read.first, read.last
                ),
            )
        })
        .collect();
    let mut replaced = 0;
    for message in messages.iter_mut() {
        if message.role != ChatRole::Tool || message.content.starts_with(STUB_PREFIX) {
            continue;
        }
        if let Some((_, stub)) = covered
            .iter()
            .find(|(call_id, _)| message.tool_call_id.as_deref() == Some(call_id))
        {
            message.content = stub.clone();
            replaced += 1;
        }
    }
    replaced
}

/// The start of a written file's stubbed content; `write_file` refuses
/// content that is only such a stub.
use crate::repository_tools::WRITTEN_STUB_PREFIX as WRITTEN_PREFIX;
/// The start of a stale read's stub.
const STALE_PREFIX: &str = "[stale: read_file ";
/// Written content shorter than this is left whole: its stub saves nothing.
const STUB_WORTH: usize = 200;

/// The index of the successful result of call `id`, when there is exactly
/// one result for it and an assistant message follows it, so the model has
/// already had one call that showed it whole.
///
/// WHY one turn: a model often writes or edits and then works on the same
/// text in its very next call; from the call after that it reads the file
/// again (seen live) or works from its own edits.
fn answered_and_seen(messages: &[ChatMessage], id: &str) -> Option<usize> {
    let mut results = messages.iter().enumerate().filter(|(_, message)| {
        message.role == ChatRole::Tool && message.tool_call_id.as_deref() == Some(id)
    });
    let (at, result) = results.next()?;
    if results.next().is_some() || result.content.starts_with("error: ") {
        return None;
    }
    messages[at + 1..]
        .iter()
        .any(|message| message.role == ChatRole::Assistant)
        .then_some(at)
}

/// Replace the `content` of each successful `write_file` call the model has
/// already seen answered with a stub naming the file and its lines; returns
/// how many it replaced (I-083 S5).
///
/// WHY: an assistant's tool-call arguments stay in the conversation like
/// tool results, so every file a worker wrote was sent again on each later
/// call: four new files were ~60k of a live attempt's 213k tokens. The
/// file itself is on disk for `read_file`.
pub(super) fn stub_written_contents(messages: &mut [ChatMessage]) -> usize {
    let stubs: Vec<(String, String)> = messages
        .iter()
        .flat_map(|message| &message.tool_calls)
        .filter(|call| call.name == "write_file")
        .filter_map(|call| {
            let content = call.args.get("content")?.as_str()?;
            let path = call.args.get("path")?.as_str()?;
            if content.len() < STUB_WORTH || content.starts_with(WRITTEN_PREFIX) {
                return None;
            }
            answered_and_seen(messages, &call.id)?;
            let lines = content.lines().count();
            Some((
                call.id.clone(),
                format!(
                    "{WRITTEN_PREFIX}{lines} lines to {}; read_file shows its current text]",
                    path.trim_start_matches("./")
                ),
            ))
        })
        .collect();
    for message in messages.iter_mut() {
        for call in &mut message.tool_calls {
            if let Some((_, stub)) = stubs.iter().find(|(id, _)| *id == call.id)
                && call.name == "write_file"
            {
                call.args["content"] = serde_json::Value::String(stub.clone());
            }
        }
    }
    stubs.len()
}

/// Replace each successful `read_file` result whose file a later successful
/// `write_file` or `edit_file` changed, once the model has seen that change
/// answered, with a stub; returns how many it replaced (I-083 S5).
///
/// WHY: the read shows text that is no longer in the file, and was sent
/// again on every later call; the current text is one `read_file` away.
pub(super) fn stub_reads_changed_later(messages: &mut [ChatMessage]) -> usize {
    // Every tool call in order: (position, id, name, path, read window).
    let mut calls = Vec::new();
    for message in messages.iter() {
        for call in &message.tool_calls {
            let Some(path) = call.args.get("path").and_then(|value| value.as_str()) else {
                continue;
            };
            let window = LineWindow::new(
                call.args.get("offset").and_then(|value| value.as_u64()),
                call.args.get("limit").and_then(|value| value.as_u64()),
            );
            calls.push((
                call.id.clone(),
                call.name.clone(),
                path.trim_start_matches("./").to_owned(),
                window.offset(),
                window.offset() + window.limit() - 1,
            ));
        }
    }
    let unique = |id: &str| calls.iter().filter(|call| call.0 == id).count() == 1;
    let stale: Vec<(String, String)> = calls
        .iter()
        .enumerate()
        .filter(|(_, (id, name, ..))| name == "read_file" && unique(id))
        .filter(|(index, (_, _, path, ..))| {
            calls[index + 1..].iter().any(|(id, name, later, ..)| {
                matches!(name.as_str(), "write_file" | "edit_file")
                    && later == path
                    && unique(id)
                    && answered_and_seen(messages, id).is_some()
            })
        })
        .map(|(_, (id, _, path, first, last))| {
            (
                id.clone(),
                format!(
                    "{STALE_PREFIX}{path} lines {first}-{last}: a later change to {path} replaced this text; read it again for the current lines]"
                ),
            )
        })
        .collect();
    let mut replaced = 0;
    for message in messages.iter_mut() {
        if message.role != ChatRole::Tool
            || message.content.starts_with(STALE_PREFIX)
            || message.content.starts_with(STUB_PREFIX)
            || message.content.starts_with("error: ")
        {
            continue;
        }
        if let Some((_, stub)) = stale
            .iter()
            .find(|(id, _)| message.tool_call_id.as_deref() == Some(id))
        {
            message.content = stub.clone();
            replaced += 1;
        }
    }
    replaced
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_core::tool::ToolCall;
    use serde_json::json;

    fn read(id: &str, path: &str, offset: Option<u64>, limit: Option<u64>) -> ChatMessage {
        let mut args = json!({ "path": path });
        if let Some(offset) = offset {
            args["offset"] = json!(offset);
        }
        if let Some(limit) = limit {
            args["limit"] = json!(limit);
        }
        ChatMessage::assistant_with_tool_calls(
            "",
            vec![ToolCall {
                id: id.into(),
                name: "read_file".into(),
                args,
            }],
        )
    }

    fn contents(messages: &[ChatMessage]) -> Vec<&str> {
        messages
            .iter()
            .filter(|message| message.role == ChatRole::Tool)
            .map(|message| message.content.as_str())
            .collect()
    }

    #[test]
    fn a_read_a_later_read_covers_becomes_a_stub() {
        let mut messages = vec![
            ChatMessage::user("change it"),
            read("r1", "src/a.rs", Some(10), Some(20)),
            ChatMessage::tool("r1", "lines 10-29"),
            read("r2", "./src/a.rs", None, None),
            ChatMessage::tool("r2", "lines 1-200"),
        ];

        assert_eq!(stub_superseded_reads(&mut messages), 1);

        assert_eq!(
            contents(&messages),
            [
                "[superseded: read_file src/a.rs lines 10-29: a later read_file result shows these lines again]",
                "lines 1-200",
            ]
        );
        // WHY: a second pass finds nothing new to shorten.
        assert_eq!(stub_superseded_reads(&mut messages), 0);
    }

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

    fn written(messages: &[ChatMessage]) -> Vec<String> {
        messages
            .iter()
            .flat_map(|message| &message.tool_calls)
            .filter(|call| call.name == "write_file")
            .map(|call| call.args["content"].as_str().unwrap_or("").to_owned())
            .collect()
    }

    /// I-083 S5: four files written in a worker's first call rode along in
    /// all 13 later calls of a live attempt (~60k of its 213k tokens).
    #[test]
    fn a_written_files_content_is_a_stub_from_the_turn_after_the_next() {
        let body = "fn main() {}\n".repeat(40);
        let mut messages = vec![
            ChatMessage::user("create it"),
            call(
                "w1",
                "write_file",
                json!({"path": "src/main.rs", "content": body}),
            ),
            ChatMessage::tool("w1", "wrote src/main.rs"),
        ];
        assert_eq!(
            stub_written_contents(&mut messages),
            0,
            "the next call still sees it"
        );
        assert_eq!(written(&messages), std::slice::from_ref(&body));

        messages.push(call("c1", "check_change", json!({})));
        messages.push(ChatMessage::tool("c1", "passed"));
        assert_eq!(stub_written_contents(&mut messages), 1);
        assert_eq!(
            written(&messages),
            ["[written: 40 lines to src/main.rs; read_file shows its current text]"]
        );
        assert_eq!(
            stub_written_contents(&mut messages),
            0,
            "a stub stays a stub"
        );

        let mut failed = vec![
            call("w2", "write_file", json!({"path": "a.rs", "content": body})),
            ChatMessage::tool("w2", "error: path 'a.rs' is not in the writable scope"),
            call("c2", "check_change", json!({})),
            ChatMessage::tool("c2", "passed"),
        ];
        assert_eq!(
            stub_written_contents(&mut failed),
            0,
            "a failed write keeps its text"
        );
    }

    /// A read whose file a later write or edit changed shows text that is no
    /// longer there; from the turn after the change, it is a stub.
    #[test]
    fn a_read_a_later_change_made_stale_is_a_stub() {
        let mut messages = vec![
            read("r1", "src/lib.rs", Some(1), Some(30)),
            ChatMessage::tool("r1", "old lines"),
            read("r2", "src/main.rs", None, None),
            ChatMessage::tool("r2", "main lines"),
            call(
                "e1",
                "edit_file",
                json!({"path": "src/lib.rs", "old_text": "a", "new_text": "b"}),
            ),
            ChatMessage::tool("e1", "edited src/lib.rs"),
        ];
        assert_eq!(
            stub_reads_changed_later(&mut messages),
            0,
            "the next call still sees it"
        );

        messages.push(call("c1", "check_change", json!({})));
        messages.push(ChatMessage::tool("c1", "passed"));
        assert_eq!(stub_reads_changed_later(&mut messages), 1);
        assert_eq!(
            contents(&messages),
            [
                "[stale: read_file src/lib.rs lines 1-30: a later change to src/lib.rs replaced this text; read it again for the current lines]",
                "main lines",
                "edited src/lib.rs",
                "passed",
            ]
        );
    }

    #[test]
    fn a_read_nothing_later_covers_is_kept_whole() {
        let mut messages = vec![
            // Disjoint and sliding windows, another file, a later error, and
            // a covering read whose result is not in yet.
            read("r1", "src/a.rs", Some(1), Some(150)),
            ChatMessage::tool("r1", "page 1"),
            read("r2", "src/a.rs", Some(151), Some(150)),
            ChatMessage::tool("r2", "page 2"),
            read("r3", "src/a.rs", Some(76), Some(150)),
            ChatMessage::tool("r3", "sliding"),
            read("r4", "src/b.rs", Some(1), Some(2000)),
            ChatMessage::tool("r4", "other file"),
            read("r5", "src/a.rs", Some(1), Some(2000)),
            ChatMessage::tool("r5", "error: file not found"),
            read("r6", "src/a.rs", Some(1), Some(2000)),
            // One id for two calls: neither result can be told apart.
            read("dup", "src/c.rs", Some(1), Some(10)),
            ChatMessage::tool("dup", "first"),
            read("dup", "src/c.rs", Some(1), Some(10)),
            ChatMessage::tool("dup", "second"),
        ];

        assert_eq!(stub_superseded_reads(&mut messages), 0);

        assert_eq!(
            contents(&messages),
            [
                "page 1",
                "page 2",
                "sliding",
                "other file",
                "error: file not found",
                "first",
                "second"
            ]
        );
    }
}
