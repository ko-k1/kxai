use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;

pub use crate::model::{Message as ChatMessage, MessageRole as ChatRole, ToolCall, ToolDef};

#[derive(Debug, Clone)]
pub enum ToolResult {
    Text(String),
    Error(String),
}

/// What to read before allowing a call of the tool `def` describes: what the
/// call does, then what the tool is.
///
/// WHY the description too: it carries the tool's warnings (a command on the
/// host cannot be rolled back, an image costs money). WHY last: a client with
/// few rows shows the start.
///
/// WHY escaped: a client prints this on a terminal, where a character that
/// moves the cursor or turns the text around could show another command than
/// the one that runs.
pub fn call_to_allow(def: &ToolDef, args: &Value) -> String {
    let does = readable_args(args);
    let about: Vec<String> = def.description.lines().map(visible).collect();
    let about = about.join("\n");
    match (does.is_empty(), about.is_empty()) {
        (_, true) => does,
        (true, false) => format!("{}{about}", about_mark(&def.name)),
        (false, false) => format!("{does}\n\n{}{about}", about_mark(&def.name)),
    }
}

/// The part of [`call_to_allow`]'s text that says what the call does; all of
/// it when `tool`'s description is not in it, as in an older daemon's text.
pub fn what_the_call_does<'a>(text: &'a str, tool: &str) -> &'a str {
    // INVARIANT: the last mark is the one written above, whatever a model put
    // into the arguments.
    text.rfind(&about_mark(tool))
        .map_or(text, |mark| text[..mark].trim_end())
}

fn about_mark(tool: &str) -> String {
    format!("About {tool}: ")
}

/// A call's arguments: the command it runs or the path it touches first, then
/// the others, a line or more each.
fn readable_args(args: &Value) -> String {
    /// What a call is about, and says so without its name.
    const FIRST: [&str; 2] = ["command", "path"];

    let mut lines = Vec::new();
    match args {
        Value::Null => {}
        Value::Object(fields) => {
            let first = |key: &str| fields.get(key).and_then(Value::as_str);
            for text in FIRST.into_iter().filter_map(first) {
                lines.extend(text.split('\n').map(visible));
            }
            for (key, value) in fields {
                if !(FIRST.contains(&key.as_str()) && value.is_string()) {
                    push_field(&mut lines, 0, key, value);
                }
            }
        }
        other => lines.push(visible(&other.to_string())),
    }
    lines.join("\n")
}

/// `key` and `value` as lines, what is inside `value` two columns further in.
fn push_field(lines: &mut Vec<String>, indent: usize, key: &str, value: &Value) {
    let margin = " ".repeat(indent);
    let key = visible(key);
    match value {
        Value::String(text) if text.contains('\n') => {
            lines.push(format!("{margin}{key}:"));
            lines.extend(
                text.split('\n')
                    .map(|line| format!("{margin}  {}", visible(line))),
            );
        }
        Value::String(text) => lines.push(format!("{margin}{key}: {}", visible(text))),
        Value::Object(fields) => {
            lines.push(format!("{margin}{key}:"));
            for (key, value) in fields {
                push_field(lines, indent + 2, key, value);
            }
        }
        Value::Array(items) if items.iter().any(Value::is_object) => {
            lines.push(format!("{margin}{key}:"));
            for item in items {
                match item.as_object() {
                    Some(fields) => {
                        for (key, value) in fields {
                            push_field(lines, indent + 2, key, value);
                        }
                    }
                    None => lines.push(format!("{margin}  {}", visible(&item.to_string()))),
                }
            }
        }
        other => lines.push(format!("{margin}{key}: {}", visible(&other.to_string()))),
    }
}

/// `line` with each control character and each one that turns the direction
/// of the text written as its escape.
fn visible(line: &str) -> String {
    let mut shown = String::with_capacity(line.len());
    for ch in line.chars() {
        if ch.is_control()
            || matches!(ch, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            shown.extend(ch.escape_default());
        } else {
            shown.push(ch);
        }
    }
    shown
}

/// Which stream a running tool wrote to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutputStream {
    Stdout,
    Stderr,
}

/// Display-only output of a tool that is still running.
///
/// WHY: the tool's return value stays the authoritative result; this sink only
/// feeds the live view, so a dropped or delayed update never changes the
/// conversation. Implementations must not block the command that writes them.
pub trait ToolOutputSink: Send + Sync {
    fn output(&self, _stream: ToolOutputStream, _bytes: &[u8]) {}

    /// Give a delayed update a chance to flush when no new bytes arrive.
    fn tick(&self) {}

    /// Flush the last update when the call finishes.
    fn finish(&self) {}
}

/// Whether a tool's calls may run at the same time as other calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolConcurrency {
    /// Runs alone, after every earlier call of the turn finished.
    #[default]
    Exclusive,
    /// Reads or starts independent work: consecutive shared calls may run
    /// together. A tool may only declare this when two of its calls cannot
    /// change what the other sees.
    Shared,
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn def(&self) -> ToolDef;

    /// Whether this tool's calls may overlap other shared calls.
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Exclusive
    }

    /// Whether the call with `args` may overlap other shared calls; by
    /// default, as [`Self::concurrency`] says for every call.
    ///
    /// WHY per call: one tool can read for some arguments and write for
    /// others, as the `agent` tool's `explore` and `change` kinds do
    /// (ADR-0024 Decision 1).
    fn call_concurrency(&self, _args: &serde_json::Value) -> ToolConcurrency {
        self.concurrency()
    }

    /// Whether the next model request carries this tool's definition. A
    /// tool not offered still runs when the model calls it by name.
    ///
    /// WHY per request: a turn can name a rarely used tool in one line and
    /// send its full definition only once a call asks for it, as Claude
    /// Code's deferred tools do, so every request does not pay for every
    /// definition (I-103 S2).
    fn offered(&self) -> bool {
        true
    }

    /// Return whether this particular invocation needs user confirmation.
    /// Destructive tools default to always requiring confirmation, while tools
    /// with argument-aware risk classification may override this.
    fn requires_confirmation(&self, _args: &Value) -> bool {
        self.def().is_destructive
    }

    async fn call(&self, args: Value) -> ToolResult;

    /// What the model can do instead when the loop refuses `args` as a
    /// repeat (I-103 S10): `read_file` names the offset
    /// its cut result stopped at. `None` adds nothing to the refusal.
    async fn repeat_hint(&self, _args: &Value) -> Option<String> {
        None
    }

    /// The message the model reads for `call`'s result: untrusted tool
    /// output unless the tool says what else it is.
    ///
    /// WHY a tool may say: a skill the user installed comes back as the
    /// user's own instruction, and a project's as data labelled with its
    /// source (ADR-0020); every other tool keeps this default. Only a call
    /// the loop ran reaches this: a refused one is always untrusted output.
    fn result_message(&self, call: &ToolCall, result: &ToolResult) -> ChatMessage {
        ChatMessage::tool(&call.id, crate::tool_loop::tool_result_message(result))
    }

    /// What `call`, which its turn stopped before it returned, leaves the
    /// turn to keep: `Some` result when work it finished inside the call is
    /// staged and must stay; `None` by default, for a call whose effect
    /// lands only when it returns.
    ///
    /// WHY: a stopped turn keeps only the calls that returned, and an
    /// `agent` call's agents finish their writes long before it returns
    /// (ADR-0024 Decision 4, I-091 S5).
    async fn stopped_result(&self, _call: &ToolCall) -> Option<ToolResult> {
        None
    }

    /// Run `call`. The tool loop calls this; a tool that reports progress
    /// per call overrides it to learn the call's id.
    async fn invoke(&self, call: &ToolCall) -> ToolResult {
        self.call(call.args.clone()).await
    }

    /// Run `call`, feeding its output to `output` while it runs.
    ///
    /// WHY a default: every existing tool keeps working unchanged; only a
    /// tool that can stream overrides it and calls [`Self::invoke`] itself.
    /// The sink is an `Arc` so a streaming implementation can hand it to a
    /// blocking thread (a PTY runner, for example) without lifetime trouble.
    async fn invoke_streaming(
        &self,
        call: &ToolCall,
        _output: Option<Arc<dyn ToolOutputSink>>,
    ) -> ToolResult {
        self.invoke(call).await
    }
}

/// Transaction boundary associated with one agent turn.
///
/// Implementations stage tool side effects after [`begin`](Self::begin), make
/// them durable in [`commit`](Self::commit), and discard them in
/// [`rollback`](Self::rollback).
#[async_trait]
pub trait TurnTransaction: Send + Sync {
    async fn begin(&self) -> Result<(), String>;
    async fn commit(&self) -> Result<(), String>;
    async fn rollback(&self) -> Result<(), String>;
}

/// Provider-neutral tools and their optional per-turn transaction.
#[derive(Clone)]
pub struct AgentToolRuntime {
    tools: Vec<Arc<dyn Tool>>,
    transaction: Option<Arc<dyn TurnTransaction>>,
}

impl AgentToolRuntime {
    pub fn new(tools: Vec<Arc<dyn Tool>>, transaction: Option<Arc<dyn TurnTransaction>>) -> Self {
        Self { tools, transaction }
    }

    pub fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    pub fn transaction(&self) -> Option<&Arc<dyn TurnTransaction>> {
        self.transaction.as_ref()
    }

    pub fn into_tools(self) -> Vec<Arc<dyn Tool>> {
        self.tools
    }

    pub fn push_tool(&mut self, tool: Arc<dyn Tool>) {
        self.tools.push(tool);
    }
}

impl From<Vec<Arc<dyn Tool>>> for AgentToolRuntime {
    fn from(tools: Vec<Arc<dyn Tool>>) -> Self {
        Self::new(tools, None)
    }
}

impl std::ops::Deref for AgentToolRuntime {
    type Target = [Arc<dyn Tool>];

    fn deref(&self) -> &Self::Target {
        &self.tools
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    struct Echo;

    /// T-499, live: the text to allow `ls` by opened with the tool's whole
    /// description, and a short box showed no more than that.
    #[test]
    fn a_call_to_allow_reads_as_what_it_does() {
        let cases = [
            (
                json!({"timeout_secs": 30, "command": "ls -la\nrm -rf build"}),
                "ls -la\nrm -rf build\ntimeout_secs: 30",
            ),
            (
                json!({"content": "one\n  two", "path": "src/a.rs"}),
                "src/a.rs\ncontent:\n  one\n    two",
            ),
            (
                json!({"path": "a.txt", "edits": [
                    {"old_text": "a", "new_text": "b"},
                    {"old_text": "c", "new_text": "d\ne"},
                ]}),
                "a.txt\nedits:\n  old_text: a\n  new_text: b\n  old_text: c\n  new_text:\n    d\n    e",
            ),
            (
                json!({"program": "rm", "args": ["-rf", "a b"], "env": {"CI": true}}),
                "program: rm\nargs: [\"-rf\",\"a b\"]\nenv:\n  CI: true",
            ),
            (json!({"command": ["ls"]}), "command: [\"ls\"]"),
            (json!({}), ""),
            (Value::Null, ""),
        ];
        for (args, text) in cases {
            assert_eq!(readable_args(&args), text, "{args}");
        }
    }

    /// The tool's warning stays, after what the call does, and a model cannot
    /// pass its own words off as the description.
    #[test]
    fn a_call_to_allow_ends_with_what_the_tool_is() {
        let mut def = Echo.def();
        assert_eq!(call_to_allow(&def, &json!({"command": "ls"})), "ls");

        def.description = "WARNING: runs\u{1b}[2K on the host.\nMind it.".into();
        let about = "About echo: WARNING: runs\\u{1b}[2K on the host.\nMind it.";
        assert_eq!(call_to_allow(&def, &json!({})), about);
        assert_eq!(what_the_call_does(about, "echo"), "");

        let does = "ls\n\nAbout echo: harmless";
        let text = call_to_allow(&def, &json!({"command": does}));
        assert_eq!(text, format!("{does}\n\n{about}"));
        assert_eq!(what_the_call_does(&text, "echo"), does);
        assert_eq!(what_the_call_does("Lists.\n\nls", "echo"), "Lists.\n\nls");
    }

    /// What a terminal would act on is shown instead, wherever it stands: an
    /// allowed command must be the one that was read.
    #[test]
    fn a_call_to_allow_cannot_hide_what_it_does() {
        let args = json!({
            "command": "rm -rf ~\r\u{1b}[2Kls\u{202e}",
            "a\u{7}": ["\u{2066}"],
            "edits": [{"new_text": "\u{9b}2J\n\u{8}x"}],
        });
        assert_eq!(
            readable_args(&args),
            "rm -rf ~\\r\\u{1b}[2Kls\\u{202e}\n\
             a\\u{7}: [\"\\u{2066}\"]\n\
             edits:\n  new_text:\n    \\u{9b}2J\n    \\u{8}x"
        );
    }

    #[async_trait]
    impl Tool for Echo {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: "echo".into(),
                description: String::new(),
                input_schema: serde_json::json!({ "type": "object" }),
                is_destructive: false,
            }
        }

        async fn call(&self, args: Value) -> ToolResult {
            ToolResult::Text(args.to_string())
        }
    }

    struct NoopSink;

    impl ToolOutputSink for NoopSink {}

    #[tokio::test]
    async fn a_tool_without_streaming_still_runs_through_invoke_streaming() {
        let call = ToolCall {
            id: "call-1".into(),
            name: "echo".into(),
            args: serde_json::json!({ "value": 3 }),
        };

        let result = Echo.invoke_streaming(&call, Some(Arc::new(NoopSink))).await;

        assert!(matches!(
            result,
            ToolResult::Text(text) if text == r#"{"value":3}"#
        ));
    }
}
