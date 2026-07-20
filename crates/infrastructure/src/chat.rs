use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_core::tool::{ChatMessage, ToolDef};

use crate::llm::SamplingBackend;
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
                }
            })
            .collect();

        let conversation = LlmConversation {
            system_prompt: system_prompt.map(|s| s.to_string()),
            messages: llm_messages,
            max_tokens: 0,
            tools: tool_defs.to_vec(),
        };

        let response = self
            .0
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
