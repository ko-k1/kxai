//! Adapter from the core sampling port to the conversational chat port.

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::{
    ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta, LlmRequestContext,
};
use koteli_core::model::context::{complete_estimated_usage, prepare_conversation};
use koteli_core::model::{Conversation as LlmConversation, Response, SamplingBackend};
use koteli_core::tool::{ChatMessage, ToolDef};
use koteli_shared::context::{ContextManifest, LlmCallTelemetry};
use tokio::sync::mpsc;

pub struct SamplingChatBackend(pub Arc<dyn SamplingBackend>);

impl SamplingChatBackend {
    fn prepare(
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tool_defs: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> (LlmConversation, ContextManifest) {
        prepare_conversation(
            LlmConversation {
                system_prompt: system_prompt.map(str::to_owned),
                messages: messages.to_vec(),
                max_tokens: 0,
                tools: tool_defs.to_vec(),
                reasoning_effort: None,
                text_only: false,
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
        stream_tx: mpsc::Sender<ChatStreamDelta>,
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
    use crate::model::{Conversation, Response};
    use koteli_shared::context::LlmUsage;
    use koteli_shared::error::LLMError;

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
