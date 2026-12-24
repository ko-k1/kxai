//! Whether a worker's attempt stalled (I-075 S2, [design]): its calls keep
//! failing, it repeats one call, or a writer makes no change for long.
//!
//! Deterministic counts over the loop's own events, never a model's
//! judgement; a stalled attempt continues on a stronger tier, or, with none
//! to move to, is warned once and ends at its next stall.
//!
//! [design]: ../../../../docs/operations/model-router.md

use koteli_core::model::ToolCall;

/// Turns in a row whose every tool call failed.
pub const FAILED_TURNS: u32 = 4;
/// The same call (name and arguments) in a row.
pub const REPEATED_CALLS: u32 = 3;
/// Model turns a writer may take without a new change.
pub const TURNS_WITHOUT_EDIT: u32 = 12;

/// The counts one attempt's stall is judged by.
#[derive(Debug, Default)]
pub struct StallWatch {
    writes: bool,
    turn_calls: u32,
    turn_failures: u32,
    failed_turns: u32,
    last_call: Option<(String, serde_json::Value)>,
    repeats: u32,
    revision: u64,
    turns_without_edit: u32,
    reason: Option<String>,
}

impl StallWatch {
    /// A watch for a worker that may write (`writes`) or only read.
    pub fn new(writes: bool) -> Self {
        Self {
            writes,
            ..Self::default()
        }
    }

    /// A tool call the model made.
    pub fn on_call(&mut self, call: &ToolCall) {
        // WHY not their text: it differs with the order of the arguments.
        let made = (call.name.clone(), call.args.clone());
        if self.last_call.as_ref() == Some(&made) {
            self.repeats += 1;
        } else {
            self.last_call = Some(made);
            self.repeats = 1;
        }
        if self.repeats >= REPEATED_CALLS && self.reason.is_none() {
            self.reason = Some(format!(
                "the same {} call {} times",
                call.name, self.repeats
            ));
        }
        self.turn_calls += 1;
    }

    /// Whether the call's result was an error.
    pub fn on_result(&mut self, failed: bool) {
        if failed {
            self.turn_failures += 1;
        }
    }

    /// A model turn starts; `revision` counts the writes recorded so far.
    pub fn on_turn(&mut self, revision: u64) {
        if self.turn_calls > 0 {
            if self.turn_failures == self.turn_calls {
                self.failed_turns += 1;
            } else {
                self.failed_turns = 0;
            }
        }
        self.turn_calls = 0;
        self.turn_failures = 0;
        if revision != self.revision {
            self.revision = revision;
            self.turns_without_edit = 0;
        } else {
            self.turns_without_edit += 1;
        }
        if self.reason.is_some() {
            return;
        }
        if self.failed_turns >= FAILED_TURNS {
            self.reason = Some(format!("{} turns of failed tool calls", self.failed_turns));
        } else if self.writes && self.turns_without_edit > TURNS_WITHOUT_EDIT {
            self.reason = Some(format!("{TURNS_WITHOUT_EDIT} turns without an edit"));
        }
    }

    /// Why the attempt stalled, once it has.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// Start counting again, after the worker was warned of its stall.
    pub fn clear(&mut self) {
        *self = Self::new(self.writes);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(name: &str, path: &str) -> ToolCall {
        ToolCall {
            id: "c".into(),
            name: name.into(),
            args: json!({ "path": path }),
        }
    }

    #[test]
    fn four_turns_of_failed_calls_stall_and_a_success_resets_them() {
        let mut watch = StallWatch::new(true);
        for turn in 0..3 {
            watch.on_turn(0);
            watch.on_call(&call("read_file", &format!("src/{turn}.rs")));
            watch.on_result(true);
        }
        watch.on_turn(0);
        assert_eq!(
            watch.reason(),
            None,
            "three failed turns are not yet a stall"
        );
        watch.on_call(&call("read_file", "src/ok.rs"));
        watch.on_result(false);
        for turn in 0..3 {
            watch.on_turn(0);
            watch.on_call(&call("read_file", &format!("src/x{turn}.rs")));
            watch.on_result(true);
        }
        watch.on_turn(0);
        assert_eq!(watch.reason(), None, "the success started the count again");
        watch.on_call(&call("read_file", "src/x9.rs"));
        watch.on_result(true);
        watch.on_turn(0);
        assert_eq!(watch.reason(), Some("4 turns of failed tool calls"));
    }

    #[test]
    fn the_same_call_three_times_stalls_and_another_breaks_the_run() {
        let mut watch = StallWatch::new(false);
        watch.on_call(&call("read_file", "src/a.rs"));
        watch.on_call(&call("read_file", "src/a.rs"));
        watch.on_call(&call("read_file", "src/b.rs"));
        watch.on_call(&call("read_file", "src/a.rs"));
        assert_eq!(watch.reason(), None);
        watch.on_call(&call("read_file", "src/a.rs"));
        watch.on_call(&call("read_file", "src/a.rs"));
        assert_eq!(watch.reason(), Some("the same read_file call 3 times"));
    }

    /// A call keeps the order its arguments were written in (I-103 S18),
    /// and a model does not always write them in the same one.
    #[test]
    fn the_same_arguments_in_another_order_are_the_same_call() {
        let mut watch = StallWatch::new(false);
        watch.on_turn(0);
        for args in [
            r#"{"path":"a.rs","limit":5}"#,
            r#"{"limit":5,"path":"a.rs"}"#,
            r#"{"path":"a.rs","limit":5}"#,
        ] {
            watch.on_call(&ToolCall {
                id: "c".into(),
                name: "read_file".into(),
                args: serde_json::from_str(args).unwrap(),
            });
        }
        assert_eq!(watch.reason(), Some("the same read_file call 3 times"));
    }

    #[test]
    fn a_writer_stalls_after_twelve_turns_without_an_edit_and_a_reader_never_does() {
        let mut writer = StallWatch::new(true);
        let mut reader = StallWatch::new(false);
        // WHY 12 calls: the first marks turn 1's start, so 11 turns completed.
        for _ in 0..12 {
            writer.on_turn(0);
            reader.on_turn(0);
        }
        assert_eq!(writer.reason(), None, "eleven completed turns are allowed");
        writer.on_turn(0);
        reader.on_turn(0);
        assert_eq!(writer.reason(), Some("12 turns without an edit"));
        assert_eq!(reader.reason(), None);

        let mut editing = StallWatch::new(true);
        for revision in 0..20 {
            editing.on_turn(revision);
        }
        assert_eq!(editing.reason(), None, "each turn changed something");
    }
}
