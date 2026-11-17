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
