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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_signature: Option<String>,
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
            reasoning: String::new(),
            reasoning_signature: None,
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
            reasoning: String::new(),
            reasoning_signature: None,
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
            reasoning: String::new(),
            reasoning_signature: None,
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
    pub reasoning: String,
    pub reasoning_signature: Option<String>,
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
        if !response.reasoning.is_empty() {
            let _ = token_tx.send(response.reasoning.clone());
        }
        Ok(response)
    }
}

#[derive(Default)]
pub(crate) struct SseDecoder {
    buffer: Vec<u8>,
}

impl SseDecoder {
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(chunk);
        let mut data = Vec::new();
        while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line = self.buffer.drain(..=end).collect::<Vec<_>>();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let Some(value) = line.strip_prefix(b"data:") else {
                continue;
            };
            let value = value.strip_prefix(b" ").unwrap_or(value);
            if let Ok(value) = String::from_utf8(value.to_vec()) {
                data.push(value);
            }
        }
        data
    }
}

#[cfg(test)]
mod sse_tests {
    use super::SseDecoder;

    #[test]
    fn decodes_data_lines_split_across_utf8_chunks() {
        let mut decoder = SseDecoder::default();
        assert!(
            decoder
                .push(b"event: message\ndata: {\"text\":\"")
                .is_empty()
        );
        assert_eq!(
            decoder.push("界\"}\n\n".as_bytes()),
            vec![r#"{"text":"界"}"#]
        );
    }
}
