use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_core::tool::{ChatMessage, ToolDef};
use kxai_shared::context::{ContextManifest, LlmCallTelemetry};
use kxai_shared::protocol::{ChatFailure, ChatStreamDelta, LlmRequestContext};
use tokio::sync::mpsc;

use crate::llm::SamplingBackend;
use crate::llm::context::{complete_estimated_usage, prepare_conversation};
use crate::llm::{Conversation as LlmConversation, Message, MessageRole, Response};

pub struct SamplingChatBackend(pub Arc<dyn SamplingBackend>);

impl SamplingChatBackend {
    fn prepare(
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tool_defs: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> (LlmConversation, ContextManifest) {
        let messages = messages
            .iter()
            .map(|message| Message {
                role: match message.role {
                    kxai_core::tool::ChatRole::User => MessageRole::User,
                    kxai_core::tool::ChatRole::Assistant => MessageRole::Assistant,
                    kxai_core::tool::ChatRole::Tool => MessageRole::Tool,
                },
                content: message.content.clone(),
                reasoning: message.reasoning.clone(),
                reasoning_signature: message.reasoning_signature.clone(),
                provider_state: message.provider_state.clone(),
                tool_call_id: message.tool_call_id.clone(),
                tool_calls: message.tool_calls.clone(),
                trust: message.trust,
                source: message.source.clone(),
            })
            .collect();
        prepare_conversation(
            LlmConversation {
                system_prompt: system_prompt.map(str::to_owned),
                messages,
                max_tokens: 0,
                tools: tool_defs.to_vec(),
            },
            request_context,
        )
    }

    fn finish(response: Response, manifest: ContextManifest) -> ChatResponse {
        let mut usage = response.usage;
        complete_estimated_usage(&mut usage, manifest.estimated_input_tokens);
        ChatResponse {
            content: response.content,
            reasoning: response.reasoning,
            reasoning_signature: response.reasoning_signature,
            provider_state: response.provider_state,
            tool_calls: response.tool_calls,
            token_usage: usage.legacy_total(),
            telemetry: Some(LlmCallTelemetry { manifest, usage }),
        }
    }
}

#[async_trait]
impl ChatBackend for SamplingChatBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tool_defs: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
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
    ) -> Result<ChatResponse, ChatFailure> {
        let (conversation, manifest) =
            Self::prepare(messages, system_prompt, tool_defs, request_context);

        let response = self
            .0
            .think(conversation)
            .await
            .map_err(|error| ChatFailure::new(error, Some(manifest.clone())))?;

        Ok(Self::finish(response, manifest))
    }

    async fn chat_with_context_stream(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tool_defs: &[ToolDef],
        request_context: &LlmRequestContext,
        stream_tx: mpsc::UnboundedSender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        let (conversation, manifest) =
            Self::prepare(messages, system_prompt, tool_defs, request_context);
        let response = self
            .0
            .think_stream(conversation, stream_tx)
            .await
            .map_err(|error| ChatFailure::new(error, Some(manifest.clone())))?;
        Ok(Self::finish(response, manifest))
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
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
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
