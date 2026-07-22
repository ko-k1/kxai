use async_trait::async_trait;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};

use super::{Conversation, Response, SamplingBackend};

pub struct MockBackend;

#[async_trait]
impl SamplingBackend for MockBackend {
    async fn think(
        &self,
        conversation: Conversation,
    ) -> Result<Response, kxai_shared::error::LLMError> {
        let last_content = conversation
            .messages
            .last()
            .map(|m| m.content.as_str())
            .unwrap_or("");
        Ok(Response {
            content: format!("[mock response to: {}]", last_content),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            token_usage: 10,
            usage: LlmUsage {
                status: LlmUsageStatus::Exact,
                total_tokens: Some(10),
                ..LlmUsage::default()
            },
            tool_calls: Vec::new(),
        })
    }
}
