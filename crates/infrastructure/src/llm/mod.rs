use async_trait::async_trait;
use kxai_core::tool::ToolCall;
use kxai_shared::context::{ContextTrust, LlmUsage};
use serde::{Deserialize, Serialize};

pub mod anthropic;
pub mod context;
pub mod gemini;
pub mod http;
pub mod mock;
pub mod openai_compat;
pub mod opencode;
pub mod provider;

pub use self::anthropic::AnthropicBackend;
pub use self::gemini::GeminiBackend;
pub use self::mock::MockBackend;
pub use self::openai_compat::OpenAiCompatibleBackend;
pub use self::opencode::OpencodeBackend;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MessageRole {
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: MessageRole,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<kxai_core::tool::ToolCall>,
    pub trust: ContextTrust,
    pub source: Option<String>,
}

impl Message {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UserInstruction,
            source: Some("user_request".into()),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::AssistantOutput,
            source: Some("assistant_response".into()),
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Tool,
            content: content.into(),
            tool_call_id: Some(tool_call_id.into()),
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some("tool_result".into()),
        }
    }
}

#[derive(Clone)]
pub struct Conversation {
    pub system_prompt: Option<String>,
    pub messages: Vec<Message>,
    pub max_tokens: u64,
    pub tools: Vec<kxai_core::tool::ToolDef>,
}

impl Conversation {
    pub fn new(system_prompt: Option<String>, messages: Vec<Message>, max_tokens: u64) -> Self {
        Self {
            system_prompt,
            messages,
            max_tokens,
            tools: Vec::new(),
        }
    }
}

pub struct Response {
    pub content: String,
    pub token_usage: u64,
    pub usage: LlmUsage,
    pub tool_calls: Vec<ToolCall>,
}

#[async_trait]
pub trait SamplingBackend: Send + Sync {
    async fn think(
        &self,
        conversation: Conversation,
    ) -> Result<Response, kxai_shared::error::LLMError>;

    async fn think_stream(
        &self,
        conversation: Conversation,
        token_tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<Response, kxai_shared::error::LLMError> {
        let response = self.think(conversation).await?;
        let _ = token_tx.send(response.content.clone());
        Ok(response)
    }
}
