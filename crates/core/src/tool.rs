use async_trait::async_trait;
use serde_json::Value;

pub use crate::model::{Message as ChatMessage, MessageRole as ChatRole, ToolCall, ToolDef};

#[derive(Debug, Clone)]
pub enum ToolResult {
    Text(String),
    Error(String),
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn def(&self) -> ToolDef;
    async fn call(&self, args: Value) -> ToolResult;
}
