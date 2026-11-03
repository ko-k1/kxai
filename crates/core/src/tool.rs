use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;

pub use crate::model::{Message as ChatMessage, MessageRole as ChatRole, ToolCall, ToolDef};

#[derive(Debug, Clone)]
pub enum ToolResult {
    Text(String),
    Error(String),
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

    /// Return whether this particular invocation needs user confirmation.
    /// Destructive tools default to always requiring confirmation, while tools
    /// with argument-aware risk classification may override this.
    fn requires_confirmation(&self, _args: &Value) -> bool {
        self.def().is_destructive
    }

    async fn call(&self, args: Value) -> ToolResult;

    /// Run `call`. The tool loop calls this; a tool that reports progress
    /// per call overrides it to learn the call's id.
    async fn invoke(&self, call: &ToolCall) -> ToolResult {
        self.call(call.args.clone()).await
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
