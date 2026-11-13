//! The project's instructions, sent to every daemon turn as guidance; the
//! file is read by [`crate::project_instructions`].

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::{
    ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta, LlmRequestContext,
};
use koteli_core::tool::{ChatMessage, ToolDef};
use tokio::sync::mpsc;

pub(crate) use crate::project_instructions::project_instructions;

/// A chat backend that sends `guidance` ahead of the conversation on every
/// call.
///
/// WHY outside the conversation: the conversation is the transcript a client
/// stores and sends back next turn. Kept there, the guidance would repeat
/// once per turn and outlive an edit of the file.
pub(crate) struct GuidedChatBackend {
    inner: Arc<dyn ChatBackend>,
    guidance: ChatMessage,
}

impl GuidedChatBackend {
    pub(crate) fn new(inner: Arc<dyn ChatBackend>, guidance: ChatMessage) -> Self {
        Self { inner, guidance }
    }

    fn with_guidance(&self, messages: &[ChatMessage]) -> Vec<ChatMessage> {
        std::iter::once(self.guidance.clone())
            .chain(messages.iter().cloned())
            .collect()
    }
}

#[async_trait]
impl ChatBackend for GuidedChatBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner
            .chat(&self.with_guidance(messages), system_prompt, tools)
            .await
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner
            .chat_with_context(
                &self.with_guidance(messages),
                system_prompt,
                tools,
                request_context,
            )
            .await
    }

    async fn chat_with_context_stream(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
        stream_tx: mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner
            .chat_with_context_stream(
                &self.with_guidance(messages),
                system_prompt,
                tools,
                request_context,
                stream_tx,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct Recording(Mutex<Vec<Vec<ChatMessage>>>);

    #[async_trait]
    impl ChatBackend for Recording {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            self.0.lock().unwrap().push(messages.to_vec());
            Ok(ChatResponse {
                content: "ok".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    #[tokio::test]
    async fn every_call_sends_the_guidance_first_and_leaves_the_conversation_alone() {
        let inner = Arc::new(Recording(Mutex::new(Vec::new())));
        let guided = GuidedChatBackend::new(
            inner.clone(),
            ChatMessage::untrusted_user(
                "conventions",
                crate::project_instructions::INSTRUCTIONS_SOURCE,
            ),
        );
        let conversation = vec![ChatMessage::user("hello")];
        let (stream_tx, _stream_rx) = mpsc::channel(4);

        guided.chat(&conversation, None, &[]).await.unwrap();
        guided
            .chat_with_context_stream(
                &conversation,
                None,
                &[],
                &LlmRequestContext::default(),
                stream_tx,
            )
            .await
            .unwrap();

        let calls = inner.0.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for call in calls.iter() {
            assert_eq!(call.len(), 2);
            assert_eq!(call[0].content, "conventions");
            assert_eq!(call[1].content, "hello");
        }
        assert_eq!(conversation.len(), 1);
    }
}
