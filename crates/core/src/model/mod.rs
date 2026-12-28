//! Provider-neutral model conversations, responses, and sampling ports.

use async_trait::async_trait;
use koteli_shared::context::{ContextManifest, ContextTrust, LlmCallTelemetry, LlmUsage};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use serde::{Deserialize, Serialize};

pub mod context;
pub mod image;

/// Definition of a tool available to a model conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    /// Stable tool name presented to the model.
    pub name: String,
    /// Human-readable behavior description.
    pub description: String,
    /// JSON Schema describing accepted arguments.
    pub input_schema: serde_json::Value,
    /// Whether execution requires destructive-action confirmation.
    pub is_destructive: bool,
}

/// One model-requested tool invocation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Provider-assigned call identifier.
    pub id: String,
    /// Name of the requested tool.
    pub name: String,
    /// Parsed JSON arguments.
    pub args: serde_json::Value,
}

/// Opaque provider continuation state carried between compatible requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderState {
    /// Provider that owns the opaque state.
    pub provider: String,
    /// Provider-defined continuation payload.
    pub data: serde_json::Value,
}

/// Role of a message in a provider-neutral model conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    /// Direct user input or another trusted user instruction.
    User,
    /// Model-produced content.
    Assistant,
    /// Output produced by a tool invocation.
    Tool,
}

/// The source of a compaction's summary ([`Message::compacted`]).
pub(crate) const COMPACTED_HISTORY: &str = "compacted_history";

/// One provider-neutral model message with trust and tool-call metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Conversation role used by model adapters.
    pub role: MessageRole,
    /// Visible message content.
    pub content: String,
    /// Provider-supplied hidden or visible reasoning content.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    /// Provider-specific signature required to continue signed reasoning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_signature: Option<String>,
    /// Opaque provider continuation state safe to round-trip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_state: Option<ProviderState>,
    /// Tool-call identifier associated with a tool response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Tool calls requested by an assistant message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Trust classification applied during context preparation.
    #[serde(default)]
    pub trust: ContextTrust,
    /// Stable source label used for trust wrapping and telemetry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Images sent with a user message to a model that reads them.
    ///
    /// WHY: only a one-off request carries images (`describe_image`); chat
    /// history stays text, so nothing persisted or on the wire grows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageInput>,
    /// The interaction scope a routed turn's message belongs to (I-074 S3):
    /// `ephemeral` messages are left out of later turns' requests after a
    /// while and out of compaction. Absent for every other message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// One image a user message carries to the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInput {
    /// IANA media type, such as `image/png`.
    pub media_type: String,
    /// The image bytes, base64-encoded (standard alphabet, padded).
    pub data: String,
}

impl Message {
    /// Construct a direct user-request message.
    pub fn user(content: impl Into<String>) -> Self {
        Self::user_instruction(content, "user_request")
    }

    /// Construct a trusted user instruction with an explicit source.
    pub fn user_instruction(content: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UserInstruction,
            source: Some(source.into()),
            images: Vec::new(),
            scope: None,
        }
    }

    /// Construct an assistant-output message.
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::assistant_with_tool_calls(content, Vec::new())
    }

    /// Construct an assistant message that requests tool calls.
    pub fn assistant_with_tool_calls(
        content: impl Into<String>,
        tool_calls: Vec<ToolCall>,
    ) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls,
            trust: ContextTrust::AssistantOutput,
            source: Some("assistant_response".into()),
            images: Vec::new(),
            scope: None,
        }
    }

    /// Construct an untrusted tool-result message.
    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Tool,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: Some(tool_call_id.into()),
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some("tool_result".into()),
            images: Vec::new(),
            scope: None,
        }
    }

    /// Construct untrusted data represented with a user role for providers.
    pub fn untrusted_user(content: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some(source.into()),
            images: Vec::new(),
            scope: None,
        }
    }

    /// Construct an untrusted assistant-role history summary.
    /// The summary a compaction puts in place of older messages.
    pub fn compacted(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some(COMPACTED_HISTORY.into()),
            images: Vec::new(),
            scope: None,
        }
    }

    /// This message with `images` attached; adapters send them only on user
    /// messages.
    pub fn with_images(self, images: Vec<ImageInput>) -> Self {
        Self { images, ..self }
    }

    /// Return whether this message is a direct request from the user.
    pub fn is_direct_user_request(&self) -> bool {
        self.role == MessageRole::User
            && matches!(
                self.trust,
                ContextTrust::Legacy | ContextTrust::UserInstruction
            )
            && matches!(self.source.as_deref(), None | Some("user_request"))
    }
}

/// Deterministic request context and cache-manifest hints.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LlmRequestContext {
    /// Stable purpose label used in telemetry and cache manifests.
    #[serde(default)]
    pub purpose: String,
    /// Optional conversation identity used by presentation adapters to
    /// correlate independently reconnectable live requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    /// Optional provider context-window size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Manifest from the preceding compatible request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_manifest: Option<ContextManifest>,
    /// Optional output-token limit for this request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// True when this model call is an automatic continuation of an in-flight
    /// agent loop (a follow-up turn after tool execution), rather than the
    /// first call of a user-initiated turn.
    #[serde(default)]
    pub automatic_continuation: bool,
    /// The thinking level the provider adapter sends; `None` sends no
    /// reasoning setting (I-043), and `Off` only where thinking can be turned
    /// off (T-500).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<koteli_shared::reasoning::ReasoningEffort>,
    /// The model must answer in text: the request still declares its tools
    /// but asks for no tool call, as a turn's last allowed call does
    /// (I-100 S1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_only: bool,
}

/// Structured failure returned by a core chat backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatFailure {
    /// Provider or validation error.
    pub error: LLMError,
    /// Prepared-context manifest, when preparation completed. Boxed so the
    /// failure itself stays small enough to return by value
    /// (`clippy::result_large_err`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Box<ContextManifest>>,
}

impl ChatFailure {
    /// Construct a chat failure with optional context metadata.
    pub fn new(error: LLMError, manifest: Option<ContextManifest>) -> Self {
        Self {
            error,
            manifest: manifest.map(Box::new),
        }
    }

    /// Construct an invalid-response failure.
    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::from(LLMError::InvalidResponse {
            reason: reason.into(),
        })
    }
}

impl From<LLMError> for ChatFailure {
    fn from(error: LLMError) -> Self {
        Self::new(error, None)
    }
}

impl std::fmt::Display for ChatFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(formatter)
    }
}

impl std::error::Error for ChatFailure {}

/// Retry metadata emitted during a streaming chat request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatRetryStatus {
    /// One-based attempt number.
    pub attempt: usize,
    /// Maximum number of attempts.
    pub max_attempts: usize,
    /// Delay before this attempt in milliseconds.
    pub delay_ms: u64,
    /// Stable provider error category.
    pub kind: ProviderErrorKind,
    /// Human-readable retry reason.
    pub message: String,
    /// Whether consumers must discard partial output from the prior attempt.
    pub reset_partial: bool,
}

/// Provider-neutral delta emitted while a chat backend is running.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatStreamDelta {
    /// Incremental reasoning content.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    /// Incremental final-answer content.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    /// Retry state transition, when a provider attempt is restarted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ChatRetryStatus>,
}

impl ChatStreamDelta {
    /// Construct a reasoning-only delta.
    pub fn reasoning(text: impl Into<String>) -> Self {
        Self {
            reasoning: text.into(),
            content: String::new(),
            retry: None,
        }
    }

    /// Construct a final-content-only delta.
    pub fn content(text: impl Into<String>) -> Self {
        Self {
            reasoning: String::new(),
            content: text.into(),
            retry: None,
        }
    }

    /// Construct a retry-state delta.
    pub fn retry(status: ChatRetryStatus) -> Self {
        Self {
            retry: Some(status),
            ..Self::default()
        }
    }
}

/// Final result returned by a core chat backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatResponse {
    /// Final assistant content.
    pub content: String,
    /// Provider-supplied reasoning content.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    /// Provider signature associated with reasoning content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_signature: Option<String>,
    /// Opaque provider continuation state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_state: Option<ProviderState>,
    /// Tool calls requested by the model.
    pub tool_calls: Vec<ToolCall>,
    /// Compatibility total token count.
    pub token_usage: u64,
    /// Structured call telemetry, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<LlmCallTelemetry>,
}

/// Complete provider-neutral input for one sampling request.
#[derive(Clone)]
pub struct Conversation {
    /// Optional system instruction.
    pub system_prompt: Option<String>,
    /// Ordered conversation messages.
    pub messages: Vec<Message>,
    /// Maximum number of output tokens requested from the provider.
    pub max_tokens: u64,
    /// Tool definitions available to the model.
    pub tools: Vec<ToolDef>,
    /// The thinking level the adapter sends; `None` sends none, and `Off`
    /// only where thinking can be turned off (I-043, T-500). Set from [`LlmRequestContext::reasoning_effort`].
    pub reasoning_effort: Option<koteli_shared::reasoning::ReasoningEffort>,
    /// Ask for no tool call while still declaring [`Self::tools`]
    /// (`tool_choice` none). Set from [`LlmRequestContext::text_only`].
    ///
    /// WHY declared, not dropped: a request that offers no tools cannot
    /// carry earlier tool calls on every provider, and the unchanged tool
    /// list keeps the request's cached prefix (I-100 S1).
    pub text_only: bool,
}

impl Conversation {
    /// Construct a conversation without tools.
    pub fn new(system_prompt: Option<String>, messages: Vec<Message>, max_tokens: u64) -> Self {
        Self {
            system_prompt,
            messages,
            max_tokens,
            tools: Vec::new(),
            reasoning_effort: None,
            text_only: false,
        }
    }
}

/// Provider-neutral result of one sampling request.
pub struct Response {
    /// Assistant response content.
    pub content: String,
    /// Provider-supplied reasoning content.
    pub reasoning: String,
    /// Provider signature associated with the reasoning content.
    pub reasoning_signature: Option<String>,
    /// Opaque provider continuation state safe to round-trip.
    pub provider_state: Option<ProviderState>,
    /// Compatibility total token count reported by older consumers.
    pub token_usage: u64,
    /// Structured token and cache usage.
    pub usage: LlmUsage,
    /// Tool calls requested by the model.
    pub tool_calls: Vec<ToolCall>,
}

/// Port implemented by concrete model-provider adapters.
#[async_trait]
pub trait SamplingBackend: Send + Sync {
    /// Execute one complete sampling request.
    async fn think(
        &self,
        conversation: Conversation,
    ) -> Result<Response, koteli_shared::error::LLMError>;

    /// Execute a sampling request while forwarding optional stream deltas.
    ///
    /// The default implementation falls back to [`Self::think`] and forwards
    /// the complete reasoning string as one delta when the receiver remains
    /// connected.
    async fn think_stream(
        &self,
        conversation: Conversation,
        stream_tx: tokio::sync::mpsc::Sender<ChatStreamDelta>,
    ) -> Result<Response, koteli_shared::error::LLMError> {
        let response = self.think(conversation).await?;
        if !response.reasoning.is_empty()
            && stream_tx
                .send(ChatStreamDelta::reasoning(response.reasoning.clone()))
                .await
                .is_err()
        {
            tracing::debug!("model stream receiver closed before fallback reasoning delivery");
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::{ImageInput, Message, MessageRole};
    use koteli_shared::context::ContextTrust;

    #[test]
    fn unified_message_retains_legacy_chat_serde_defaults() {
        let message: Message = serde_json::from_value(serde_json::json!({
            "role": "user",
            "content": "legacy"
        }))
        .unwrap();

        assert_eq!(message.role, MessageRole::User);
        assert_eq!(message.trust, ContextTrust::Legacy);
        assert!(message.source.is_none());

        let encoded = serde_json::to_value(message).unwrap();
        assert!(encoded.get("source").is_none());
        assert!(encoded.get("reasoning").is_none());
        assert!(encoded.get("tool_calls").is_none());
        assert!(encoded.get("images").is_none());
    }

    #[test]
    fn images_round_trip_only_when_present() {
        let image = ImageInput {
            media_type: "image/png".into(),
            data: "iVBORw==".into(),
        };
        let message = Message::user("what is this?").with_images(vec![image.clone()]);
        assert!(message.is_direct_user_request());

        let encoded = serde_json::to_value(&message).unwrap();
        assert_eq!(encoded["images"][0]["media_type"], "image/png");
        let decoded: Message = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.images, vec![image]);

        let text_only = serde_json::to_value(Message::user("hi")).unwrap();
        assert!(text_only.get("images").is_none(), "{text_only}");
    }
}
