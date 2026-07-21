use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_core::tool::{ChatMessage, ToolDef};
use kxai_shared::context::LlmCallTelemetry;
use kxai_shared::protocol::LlmRequestContext;

use crate::llm::SamplingBackend;
use crate::llm::context::{complete_estimated_usage, prepare_conversation};
use crate::llm::{Conversation as LlmConversation, Message, MessageRole};

pub struct SamplingChatBackend(pub Arc<dyn SamplingBackend>);

#[async_trait]
impl ChatBackend for SamplingChatBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tool_defs: &[ToolDef],
    ) -> Result<ChatResponse, String> {
        self.chat_with_context(
            messages,
            system_prompt,
            tool_defs,
            &LlmRequestContext::default(),
        )
        .await
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tool_defs: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, String> {
        let llm_messages: Vec<Message> = messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    kxai_core::tool::ChatRole::User => MessageRole::User,
                    kxai_core::tool::ChatRole::Assistant => MessageRole::Assistant,
                    kxai_core::tool::ChatRole::Tool => MessageRole::Tool,
                };
                Message {
                    role,
                    content: m.content.clone(),
                    tool_call_id: m.tool_call_id.clone(),
                    tool_calls: m.tool_calls.clone(),
                    trust: m.trust,
                    source: m.source.clone(),
                }
            })
            .collect();

        let conversation = LlmConversation {
            system_prompt: system_prompt.map(|s| s.to_string()),
            messages: llm_messages,
            max_tokens: 0,
            tools: tool_defs.to_vec(),
        };
        let (conversation, manifest) = prepare_conversation(conversation, request_context);

        let response = self
            .0
            .think(conversation)
            .await
            .map_err(|e| e.to_string())?;

        let mut usage = response.usage;
        complete_estimated_usage(&mut usage, manifest.estimated_input_tokens);
        let token_usage = usage.legacy_total();
        Ok(ChatResponse {
            content: response.content,
            tool_calls: response.tool_calls,
            token_usage,
            telemetry: Some(LlmCallTelemetry { manifest, usage }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{Conversation, Response};
    use kxai_shared::context::LlmUsage;
    use kxai_shared::error::LLMError;

    struct EstimatedBackend;

    #[async_trait]
    impl SamplingBackend for EstimatedBackend {
        async fn think(&self, _conversation: Conversation) -> Result<Response, LLMError> {
            Ok(Response {
                content: "ok".into(),
                token_usage: 1,
                usage: LlmUsage::estimated(0, 1),
                tool_calls: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn estimated_legacy_total_includes_resolved_input_context() {
        let backend = SamplingChatBackend(Arc::new(EstimatedBackend));
        let response = backend
            .chat_with_context(
                &[ChatMessage::user("hello")],
                Some("system"),
                &[],
                &LlmRequestContext::default(),
            )
            .await
            .unwrap();

        let telemetry = response.telemetry.unwrap();
        assert_eq!(response.token_usage, telemetry.usage.legacy_total());
        assert!(response.token_usage > 1);
    }
}
