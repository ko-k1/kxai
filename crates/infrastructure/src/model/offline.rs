//! Deterministic production adapter for explicitly offline operation.

use super::usage::ExactUsage;
use super::{Conversation, Response, SamplingBackend};
use async_trait::async_trait;

/// Deterministic offline backend used when no remote provider is configured.
pub struct OfflineBackend;

#[async_trait]
impl SamplingBackend for OfflineBackend {
    async fn think(
        &self,
        conversation: Conversation,
    ) -> Result<Response, koteli_shared::error::LLMError> {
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
            usage: ExactUsage {
                input_tokens: None,
                output_tokens: None,
                cached_input_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
                total_tokens: Some(10),
            }
            .finish(),
            tool_calls: Vec::new(),
        })
    }
}
