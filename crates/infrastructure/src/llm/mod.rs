use async_trait::async_trait;
use kxai_core::tool::ToolCall;
use kxai_shared::context::{ContextTrust, LlmUsage};
use kxai_shared::protocol::{ChatStreamDelta, ProviderState};
use serde::{Deserialize, Serialize};

pub mod anthropic;
pub mod context;
pub mod gemini;
pub mod http;
pub mod mock;
pub mod openai_compat;
pub mod provider;

pub use self::anthropic::AnthropicBackend;
pub use self::gemini::GeminiBackend;
pub use self::mock::MockBackend;
pub use self::openai_compat::OpenAiCompatibleBackend;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_state: Option<ProviderState>,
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
            provider_state: None,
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
            provider_state: None,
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
            provider_state: None,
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
    pub provider_state: Option<ProviderState>,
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
        stream_tx: tokio::sync::mpsc::UnboundedSender<ChatStreamDelta>,
    ) -> Result<Response, kxai_shared::error::LLMError> {
        let response = self.think(conversation).await?;
        if !response.reasoning.is_empty() {
            let _ = stream_tx.send(ChatStreamDelta::reasoning(response.reasoning.clone()));
        }
        Ok(response)
    }
}

const MAX_SSE_EVENT_BYTES: usize = 1024 * 1024;

#[derive(Default)]
pub(crate) struct SseDecoder {
    buffer: Vec<u8>,
    data_lines: Vec<String>,
    data_bytes: usize,
}

impl SseDecoder {
    pub(crate) fn push(
        &mut self,
        chunk: &[u8],
    ) -> Result<Vec<String>, kxai_shared::error::LLMError> {
        self.buffer.extend_from_slice(chunk);
        self.check_size()?;
        let mut data = Vec::new();
        while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line = self.buffer.drain(..=end).collect::<Vec<_>>();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(event) = self.consume_line(line)? {
                data.push(event);
            }
        }
        Ok(data)
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<String>, kxai_shared::error::LLMError> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let mut line = std::mem::take(&mut self.buffer);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(event) = self.consume_line(line)? {
                events.push(event);
            }
        }
        if !self.data_lines.is_empty() {
            events.push(self.take_event());
        }
        Ok(events)
    }

    fn consume_line(
        &mut self,
        line: Vec<u8>,
    ) -> Result<Option<String>, kxai_shared::error::LLMError> {
        if line.is_empty() {
            return Ok((!self.data_lines.is_empty()).then(|| self.take_event()));
        }
        let line = String::from_utf8(line).map_err(|error| {
            kxai_shared::error::LLMError::InvalidResponse {
                reason: format!("SSE event was not valid UTF-8: {error}"),
            }
        })?;
        let Some(value) = line.strip_prefix("data:") else {
            return Ok(None);
        };
        let value = value.strip_prefix(' ').unwrap_or(value).to_string();
        self.data_bytes = self.data_bytes.saturating_add(value.len());
        self.data_lines.push(value);
        self.check_size()?;
        Ok(None)
    }

    fn take_event(&mut self) -> String {
        self.data_bytes = 0;
        std::mem::take(&mut self.data_lines).join("\n")
    }

    fn check_size(&self) -> Result<(), kxai_shared::error::LLMError> {
        if self.buffer.len().saturating_add(self.data_bytes) > MAX_SSE_EVENT_BYTES {
            return Err(kxai_shared::error::LLMError::InvalidResponse {
                reason: format!("SSE event exceeds {MAX_SSE_EVENT_BYTES} bytes"),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod sse_tests {
    use super::{MAX_SSE_EVENT_BYTES, SseDecoder};

    #[test]
    fn decodes_data_lines_split_across_utf8_chunks() {
        let mut decoder = SseDecoder::default();
        assert!(
            decoder
                .push(b"event: message\ndata: {\"text\":\"")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            decoder.push("界\"}\n\n".as_bytes()).unwrap(),
            vec![r#"{"text":"界"}"#]
        );
    }

    #[test]
    fn combines_multiline_crlf_and_flushes_unterminated_events() {
        let mut decoder = SseDecoder::default();
        assert_eq!(
            decoder
                .push(b"data: first\r\ndata: second\r\n\r\ndata: last")
                .unwrap(),
            vec!["first\nsecond"]
        );
        assert_eq!(decoder.finish().unwrap(), vec!["last"]);
    }

    #[test]
    fn rejects_oversized_incomplete_events() {
        let mut decoder = SseDecoder::default();
        let error = decoder
            .push(&vec![b'x'; MAX_SSE_EVENT_BYTES + 1])
            .unwrap_err();
        assert!(error.to_string().contains("exceeds"));
    }
}
