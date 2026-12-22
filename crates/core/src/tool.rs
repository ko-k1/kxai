use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;

pub use crate::model::{Message as ChatMessage, MessageRole as ChatRole, ToolCall, ToolDef};

#[derive(Debug, Clone)]
pub enum ToolResult {
    Text(String),
    Error(String),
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
    /// repeat of the call before (I-103 S10): `read_file` names the offset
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
    use super::*;

    struct Echo;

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
