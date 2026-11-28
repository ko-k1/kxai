//! Ephemeral turns kept out of later context (I-074 S3, [design]).
//!
//! A turn the router scopes `ephemeral` (an answer naming nothing of the
//! project) has its messages marked when it ends. Each later request leaves
//! them out once they precede the conversation's last [`KEPT_TURNS`] user
//! turns, and compaction leaves them all out; the stored conversation, and
//! what clients show, keep them.
//!
//! [design]: ../../../../../docs/semantic/interaction-routing.md

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::{
    ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta, LlmRequestContext,
};
use koteli_core::model::MessageRole;
use koteli_core::tool::{ChatMessage, ToolDef};
use tokio::sync::mpsc;

/// The scope an ephemeral turn's messages carry.
pub(crate) const EPHEMERAL: &str = "ephemeral";

/// User turns after which an ephemeral exchange still reaches the model, so a
/// follow-up question sees the answer it follows.
pub(crate) const KEPT_TURNS: usize = 3;

/// Whether `message` is something the user asked, not a notice the daemon
/// added.
fn is_request(message: &ChatMessage) -> bool {
    message.role == MessageRole::User
        && message
            .source
            .as_deref()
            .is_none_or(|source| source == "user_request")
}

/// Mark `messages[from..]`, one ephemeral turn's, as ephemeral.
pub(crate) fn mark(messages: &mut [ChatMessage], from: usize) {
    for message in messages.iter_mut().skip(from) {
        message.scope = Some(EPHEMERAL.to_owned());
    }
}

/// `messages` without the ephemeral ones before the last [`KEPT_TURNS`] user
/// turns.
///
/// WHY a whole turn's messages: an ephemeral turn's tool calls and results are
/// marked with it, so leaving it out never splits a call from its result.
pub(crate) fn kept(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    let requests: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| is_request(message))
        .map(|(at, _)| at)
        .collect();
    let Some(&recent) = requests
        .len()
        .checked_sub(KEPT_TURNS)
        .and_then(|at| requests.get(at))
    else {
        return messages.to_vec();
    };
    messages
        .iter()
        .enumerate()
        .filter(|(at, message)| *at >= recent || message.scope.as_deref() != Some(EPHEMERAL))
        .map(|(_, message)| message.clone())
        .collect()
}

/// `messages` without any ephemeral one, for compaction.
pub(crate) fn without_ephemeral<M: Clone>(
    messages: &[M],
    scope: impl Fn(&M) -> Option<&str>,
) -> Vec<M> {
    messages
        .iter()
        .filter(|message| scope(message) != Some(EPHEMERAL))
        .cloned()
        .collect()
}

/// A chat backend whose requests leave out the old ephemeral messages.
pub(crate) struct ScopedChatBackend {
    inner: Arc<dyn ChatBackend>,
}

impl ScopedChatBackend {
    pub(crate) fn new(inner: Arc<dyn ChatBackend>) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl ChatBackend for ScopedChatBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner.chat(&kept(messages), system_prompt, tools).await
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner
            .chat_with_context(&kept(messages), system_prompt, tools, request_context)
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
                &kept(messages),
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
    use super::*;

    fn ephemeral(mut message: ChatMessage) -> ChatMessage {
        message.scope = Some(EPHEMERAL.into());
        message
    }

    fn texts(messages: &[ChatMessage]) -> Vec<&str> {
        messages
            .iter()
            .map(|message| message.content.as_str())
            .collect()
    }

    #[test]
    fn an_ephemeral_exchange_leaves_requests_after_three_user_turns() {
        let mut messages = vec![
            ephemeral(ChatMessage::user("what is a trait?")),
            ephemeral(ChatMessage::assistant("a set of methods")),
            ChatMessage::user("fix src/lib.rs"),
            ChatMessage::assistant("done"),
            ChatMessage::user("now src/a.rs"),
        ];
        assert_eq!(
            texts(&kept(&messages)),
            texts(&messages),
            "within three user turns it stays"
        );

        messages.push(ChatMessage::assistant("done"));
        messages.push(ChatMessage::user("and src/b.rs"));
        assert_eq!(
            texts(&kept(&messages)),
            [
                "fix src/lib.rs",
                "done",
                "now src/a.rs",
                "done",
                "and src/b.rs"
            ]
        );

        let mut notice = ChatMessage::user_instruction("Paused task-1", "task_notice");
        notice.scope = None;
        messages.insert(2, notice);
        assert!(
            texts(&kept(&messages)).contains(&"Paused task-1"),
            "a notice is no user turn and no ephemeral message"
        );
    }

    #[test]
    fn marking_covers_the_turn_only_and_compaction_drops_every_ephemeral_message() {
        let mut messages = vec![
            ChatMessage::user("fix src/lib.rs"),
            ChatMessage::user("what is a trait?"),
            ChatMessage::assistant("a set of methods"),
        ];
        mark(&mut messages, 1);
        assert_eq!(messages[0].scope, None);
        assert_eq!(messages[1].scope.as_deref(), Some(EPHEMERAL));
        assert_eq!(messages[2].scope.as_deref(), Some(EPHEMERAL));
        assert_eq!(
            texts(&without_ephemeral(&messages, |message| message
                .scope
                .as_deref())),
            ["fix src/lib.rs"]
        );
    }
}
