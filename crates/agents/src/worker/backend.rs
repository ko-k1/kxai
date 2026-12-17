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

pub struct SamplingWorkerBackend {
    backend: Arc<dyn SamplingBackend>,
    max_tokens: u64,
    guidance: Vec<ChatMessage>,
}

impl SamplingWorkerBackend {
    pub fn new(backend: Arc<dyn SamplingBackend>, max_tokens: u64) -> Self {
        Self {
            backend,
            max_tokens,
            guidance: Vec::new(),
        }
    }

    /// Send `guidance`, in order, after the conversation's first message,
    /// the task, on every call, without adding it to the conversation the
    /// caller keeps.
    pub fn with_guidance(mut self, guidance: Vec<ChatMessage>) -> Self {
        self.guidance = guidance;
        self
    }

    fn messages(&self, messages: &[ChatMessage]) -> Vec<ChatMessage> {
        if self.guidance.is_empty() {
            return messages.to_vec();
        }
        let split = messages.len().min(1);
        let mut sent = Vec::with_capacity(messages.len() + self.guidance.len());
        sent.extend_from_slice(&messages[..split]);
        sent.extend(self.guidance.iter().cloned());
        sent.extend_from_slice(&messages[split..]);
        sent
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
                messages: self.messages(messages),
                max_tokens: self.max_tokens,
                tools: tools.to_vec(),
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
        stream_tx: mpsc::Sender<ChatStreamDelta>,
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
