use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_core::tool::{ChatMessage, ChatRole, ToolDef};
use kxai_infrastructure::llm::context::{complete_estimated_usage, prepare_conversation};
use kxai_infrastructure::llm::{
    Conversation as LlmConversation, Message, MessageRole, Response, SamplingBackend,
};
use kxai_shared::context::{ContextManifest, LlmCallTelemetry};
use kxai_shared::protocol::{ChatFailure, ChatStreamDelta, LlmRequestContext};
use tokio::sync::mpsc;

pub struct SamplingWorkerBackend {
    backend: Arc<dyn SamplingBackend>,
    max_tokens: u64,
}

impl SamplingWorkerBackend {
    pub fn new(backend: Arc<dyn SamplingBackend>, max_tokens: u64) -> Self {
        Self {
            backend,
            max_tokens,
        }
    }

    fn prepare(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> (LlmConversation, ContextManifest) {
        prepare_conversation(
            LlmConversation {
                system_prompt: system_prompt.map(str::to_owned),
                messages: messages.iter().map(to_llm_message).collect(),
                max_tokens: self.max_tokens,
                tools: tools.to_vec(),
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
impl ChatBackend for SamplingWorkerBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.chat_with_context(
            messages,
            system_prompt,
            tools,
            &LlmRequestContext::default(),
        )
        .await
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        let (conversation, manifest) =
            self.prepare(messages, system_prompt, tools, request_context);
        let response = self
            .backend
            .think(conversation)
            .await
            .map_err(|error| ChatFailure::new(error, Some(manifest.clone())))?;
        Ok(Self::finish(response, manifest))
    }

    async fn chat_with_context_stream(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
        stream_tx: mpsc::UnboundedSender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        let (conversation, manifest) =
            self.prepare(messages, system_prompt, tools, request_context);
        let response = self
            .backend
            .think_stream(conversation, stream_tx)
            .await
            .map_err(|error| ChatFailure::new(error, Some(manifest.clone())))?;
        Ok(Self::finish(response, manifest))
    }
}

fn to_llm_message(message: &ChatMessage) -> Message {
    let role = match message.role {
        ChatRole::User => MessageRole::User,
        ChatRole::Assistant => MessageRole::Assistant,
        ChatRole::Tool => MessageRole::Tool,
    };
    Message {
        role,
        content: message.content.clone(),
        reasoning: message.reasoning.clone(),
        reasoning_signature: message.reasoning_signature.clone(),
        provider_state: message.provider_state.clone(),
        tool_call_id: message.tool_call_id.clone(),
        tool_calls: message.tool_calls.clone(),
        trust: message.trust,
        source: message.source.clone(),
    }
}
