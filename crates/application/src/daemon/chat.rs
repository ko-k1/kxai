//! Provider-neutral daemon chat use case.

use std::sync::Arc;

use kxai_core::chat::{
    CHAT_STREAM_CHANNEL_CAPACITY, ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta,
};
use kxai_infrastructure::model::SamplingChatBackend;
use kxai_protocol::{ChatCompletionDelta, ChatCompletionParams, ChatCompletionResult};
use kxai_shared::error::LLMError;
use tokio::sync::mpsc;

use crate::ApplicationBehaviorFactory;
use crate::protocol_conversion::{
    chat_failure_from_core, chat_request_to_core, chat_response_from_core,
    chat_stream_delta_from_core,
};

#[derive(Clone)]
pub struct ChatService {
    behaviors: Arc<ApplicationBehaviorFactory>,
}

impl ChatService {
    pub fn new(behaviors: Arc<ApplicationBehaviorFactory>) -> Self {
        Self { behaviors }
    }

    /// Resolve the configured provider/profile as a core chat backend for
    /// in-process presentation adapters such as the CLI.
    pub async fn backend(
        &self,
        profile_name: Option<&str>,
    ) -> Result<Arc<dyn ChatBackend>, ChatFailure> {
        let resolved = self
            .behaviors
            .resolve_chat_backend(profile_name)
            .await
            .map_err(|error| {
                ChatFailure::from(LLMError::InvalidResponse {
                    reason: error.to_string(),
                })
            })?;
        Ok(Arc::new(SamplingChatBackend(resolved.backend)))
    }

    pub async fn complete(
        &self,
        params: ChatCompletionParams,
    ) -> Result<ChatCompletionResult, kxai_protocol::ChatFailure> {
        self.run(params, None)
            .await
            .map(chat_response_from_core)
            .map_err(chat_failure_from_core)
    }

    pub async fn complete_stream(
        &self,
        request_id: u64,
        params: ChatCompletionParams,
        output: mpsc::Sender<ChatCompletionDelta>,
    ) -> Result<ChatCompletionResult, kxai_protocol::ChatFailure> {
        let (core_tx, mut core_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
        let run = self.run(params, Some(core_tx));
        let forward = async move {
            while let Some(delta) = core_rx.recv().await {
                let delta = chat_stream_delta_from_core(delta);
                if output
                    .send(ChatCompletionDelta {
                        request_id,
                        reasoning: delta.reasoning,
                        content: delta.content,
                        retry: delta.retry,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        };
        let (result, ()) = tokio::join!(run, forward);
        result
            .map(chat_response_from_core)
            .map_err(chat_failure_from_core)
    }

    async fn run(
        &self,
        params: ChatCompletionParams,
        stream: Option<mpsc::Sender<ChatStreamDelta>>,
    ) -> Result<ChatResponse, ChatFailure> {
        let mut params = chat_request_to_core(params);
        let resolved = self
            .behaviors
            .resolve_chat_backend(params.profile_name.as_deref())
            .await
            .map_err(|error| {
                ChatFailure::from(LLMError::InvalidResponse {
                    reason: error.to_string(),
                })
            })?;
        let system_prompt = resolved
            .prompt
            .as_deref()
            .filter(|prompt| !prompt.trim().is_empty())
            .or(params.system_prompt.as_deref());
        params.request_context.context_window = resolved.context_window;
        let backend = SamplingChatBackend(resolved.backend);

        match stream {
            Some(stream) => {
                backend
                    .chat_with_context_stream(
                        &params.messages,
                        system_prompt,
                        &params.tools,
                        &params.request_context,
                        stream,
                    )
                    .await
            }
            None => {
                backend
                    .chat_with_context(
                        &params.messages,
                        system_prompt,
                        &params.tools,
                        &params.request_context,
                    )
                    .await
            }
        }
    }
}
