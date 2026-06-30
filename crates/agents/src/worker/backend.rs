use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_core::tool::{ChatMessage, ChatRole, ToolDef};
use kxai_infrastructure::llm::{
    Conversation as LlmConversation, Message, MessageRole, SamplingBackend,
};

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
}

#[async_trait]
impl ChatBackend for SamplingWorkerBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, String> {
        let messages = messages.iter().map(to_llm_message).collect();
        let conversation = LlmConversation {
            system_prompt: system_prompt.map(str::to_string),
            messages,
            max_tokens: self.max_tokens,
            tools: tools.to_vec(),
        };
        let response = self
            .backend
            .think(conversation)
            .await
            .map_err(|e| e.to_string())?;
        Ok(ChatResponse {
            content: response.content,
            tool_calls: response.tool_calls,
            token_usage: response.token_usage,
        })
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
        tool_call_id: message.tool_call_id.clone(),
        tool_calls: message.tool_calls.clone(),
    }
}
