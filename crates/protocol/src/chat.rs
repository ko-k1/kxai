//! Chat request, response, failure, and streaming DTOs.

use serde::{Deserialize, Serialize};

use koteli_shared::context::{ContextManifest, ContextTrust, LlmCallTelemetry};
use koteli_shared::error::{LLMError, ProviderErrorKind};

/// Wire definition for a tool available during a chat request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub is_destructive: bool,
}

/// Wire representation of one model-requested tool call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: serde_json::Value,
}

/// Opaque provider continuation state carried between compatible requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderState {
    pub provider: String,
    pub data: serde_json::Value,
}

/// One chat message at the daemon boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_state: Option<ProviderState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub trust: ContextTrust,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The interaction scope of a routed turn's message (I-074 S3);
    /// `ephemeral` messages stay in the conversation but leave later turns'
    /// requests after a while. Absent for every other message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// The `source` of a notice the daemon adds to a conversation: about a task
/// it resumed on its own after a restart (ADR-0017), or about a request that
/// was stopped before its answer (T-494). Clients show it as a notice, not
/// as something the user typed.
pub const TASK_NOTICE_SOURCE: &str = "task_notice";

impl ChatMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self::user_instruction(content, "user_request")
    }

    pub fn user_instruction(content: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UserInstruction,
            source: Some(source.into()),
            scope: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::AssistantOutput,
            source: Some("assistant_response".into()),
            scope: None,
        }
    }

    pub fn assistant_with_tool_calls(
        content: impl Into<String>,
        tool_calls: Vec<ToolCall>,
    ) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls,
            trust: ContextTrust::AssistantOutput,
            source: Some("assistant_response".into()),
            scope: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Tool,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: Some(tool_call_id.into()),
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some("tool_result".into()),
            scope: None,
        }
    }

    pub fn untrusted_user(content: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some(source.into()),
            scope: None,
        }
    }

    pub fn compacted(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some("compacted_history".into()),
            scope: None,
        }
    }

    pub fn is_direct_user_request(&self) -> bool {
        self.role == ChatRole::User
            && matches!(
                self.trust,
                ContextTrust::Legacy | ContextTrust::UserInstruction
            )
            && matches!(self.source.as_deref(), None | Some("user_request"))
    }
}

/// Role of a message in the chat wire contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    User,
    Assistant,
    Tool,
}

/// Parameters accepted by chat completion RPC methods.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatCompletionParams {
    #[serde(default)]
    pub profile_name: Option<String>,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub tools: Vec<ToolDef>,
    #[serde(default)]
    pub request_context: LlmRequestContext,
}

/// Deterministic request context and cache-manifest hints.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LlmRequestContext {
    #[serde(default)]
    pub purpose: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_manifest: Option<ContextManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub automatic_continuation: bool,
}

/// Final result returned by a chat completion RPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatCompletionResult {
    pub content: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_state: Option<ProviderState>,
    pub tool_calls: Vec<ToolCall>,
    pub token_usage: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<LlmCallTelemetry>,
}

/// Structured chat failure transported alongside the compatibility error text.
/// The manifest is boxed so the failure stays small enough to return by
/// value (`clippy::result_large_err`); the wire format is unchanged.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatFailure {
    pub error: LLMError,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Box<ContextManifest>>,
}

impl ChatFailure {
    pub fn new(error: LLMError, manifest: Option<ContextManifest>) -> Self {
        Self {
            error,
            manifest: manifest.map(Box::new),
        }
    }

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
    pub attempt: usize,
    pub max_attempts: usize,
    pub delay_ms: u64,
    pub kind: ProviderErrorKind,
    pub message: String,
    pub reset_partial: bool,
}

/// Provider-neutral delta used by chat stream adapters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatStreamDelta {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ChatRetryStatus>,
}

impl ChatStreamDelta {
    pub fn reasoning(text: impl Into<String>) -> Self {
        Self {
            reasoning: text.into(),
            content: String::new(),
            retry: None,
        }
    }

    pub fn content(text: impl Into<String>) -> Self {
        Self {
            reasoning: String::new(),
            content: text.into(),
            retry: None,
        }
    }

    pub fn retry(status: ChatRetryStatus) -> Self {
        Self {
            retry: Some(status),
            ..Self::default()
        }
    }
}

/// One out-of-band delta frame for a streaming chat request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionDelta {
    pub request_id: u64,
    #[serde(default)]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ChatRetryStatus>,
}

/// Lifecycle state of a daemon-owned streaming chat session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatSessionStatus {
    Running,
    Completed,
    Failed,
}

/// Result returned after starting a daemon-owned chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionStartResult {
    pub session_id: String,
    /// Cursor of the first delta not yet observed by the caller.
    pub next_cursor: u64,
    pub status: ChatSessionStatus,
    /// The running task the message joined instead of starting a turn
    /// (I-063 S2); absent for a turn that started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined_task: Option<String>,
}

/// Parameters used to attach to a live or retained chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionAttachParams {
    pub session_id: String,
    /// Cursor of the first delta the caller needs. Omission starts at zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u64>,
    /// The newer events this client decodes (`user_message`,
    /// `prompt_resolved`); names it does not know are ignored. Each event
    /// left out arrives as an empty delta at its cursor, so the sequence
    /// stays unbroken.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

/// Parameters used to inspect a daemon-owned chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionIdParams {
    pub session_id: String,
}

/// Parameters used to find the newest stream for a persisted conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionResolveParams {
    pub conversation_id: String,
}

/// Parameters used to cancel a daemon-owned chat session by conversation id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionCancelParams {
    pub conversation_id: String,
}

/// Result returned after attempting to cancel a daemon-owned chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionCancelledResult {
    pub cancelled: bool,
}

/// One replayable delta in a daemon-owned chat session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSessionDelta {
    pub session_id: String,
    pub cursor: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ChatRetryStatus>,
    /// Set when the session runs a daemon-owned agent turn rather than a bare
    /// provider call.
    ///
    /// WHY: the agent loop reuses this session's replay, cursor, and
    /// attachment machinery instead of duplicating it. A peer that predates
    /// the agent loop omits the field and still decodes text-only deltas.
    ///
    /// Boxed so a text delta stays small: a session retains thousands of them
    /// for replay, and only a handful carry an event. The wire form is the
    /// same either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Box<crate::agent_loop::ChatAgentEvent>>,
}

/// Out-of-band chat-session delta frame associated with one attach request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSessionDeltaFrame {
    pub request_id: u64,
    #[serde(flatten)]
    pub delta: ChatSessionDelta,
}

/// The attach event name a client asks for to get heartbeats (I-092, D37),
/// once the daemon lists [`crate::HEARTBEATS`] in its status features.
pub const EVENT_HEARTBEAT: &str = "heartbeat";

/// Seconds between heartbeats on an attach stream that asked for them; a
/// client that hears nothing for three of them takes the link as dropped.
pub const HEARTBEAT_INTERVAL_SECS: u64 = 15;

/// A frame on an attach stream that says only that the daemon and the link
/// are alive (I-092, D37): sent every `heartbeat` seconds to an attach that
/// asked for [`EVENT_HEARTBEAT`], never to one that did not. It carries no
/// session or run id and no cursor, so it never enters a turn's replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSessionHeartbeatFrame {
    pub request_id: u64,
    /// Seconds until the next heartbeat.
    pub heartbeat: u64,
}

impl ChatSessionHeartbeatFrame {
    /// Whether a frame on an attach stream is a heartbeat: it has
    /// `heartbeat` and names no session or run.
    pub fn is_heartbeat(frame: &serde_json::Value) -> bool {
        frame.get("heartbeat").is_some()
            && frame.get("session_id").is_none()
            && frame.get("run_id").is_none()
    }
}

/// Point-in-time state returned by `chat_session.get`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSessionResult {
    pub session_id: String,
    pub status: ChatSessionStatus,
    /// Cursor immediately after the newest delta produced by the session.
    pub next_cursor: u64,
    /// Oldest cursor the session still replays; attaching earlier is a gap.
    /// Absent from older daemons, which read as 0.
    #[serde(default)]
    pub oldest_cursor: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ChatCompletionResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<ChatFailure>,
}

/// Current stream binding for a persisted conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSessionResolveResult {
    pub conversation_id: String,
    pub session_id: String,
    pub status: ChatSessionStatus,
    pub next_cursor: u64,
    /// Oldest cursor the session still replays.
    ///
    /// WHY: a session keeps a bounded replay, and one agent turn can outgrow
    /// it. A client joining late attaches here rather than at 0, which would
    /// be a gap. Absent from older daemons, which read as 0.
    #[serde(default)]
    pub oldest_cursor: u64,
    /// Request that created the current provider stream. Late observers use
    /// this to reconstruct complete tool-loop history at terminal delivery.
    pub request: ChatCompletionParams,
    /// A client interrupted this conversation since its last user turn.
    /// The daemon refuses automatic continuations while set, so a finished
    /// tool-loop session will never be followed by another: observers
    /// waiting for one must stop. Absent from older daemons.
    #[serde(default)]
    pub interrupted: bool,
    /// How long the run has taken: until now while it runs, or until its
    /// end. A client that joins late cannot know it. Absent from older
    /// daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_s_scope_is_absent_unless_set_and_an_older_one_reads_without_it() {
        let plain = serde_json::to_value(ChatMessage::user("hi")).unwrap();
        assert!(plain.get("scope").is_none(), "{plain}");
        let mut ephemeral = ChatMessage::user("what is a trait?");
        ephemeral.scope = Some("ephemeral".into());
        let written = serde_json::to_value(&ephemeral).unwrap();
        assert_eq!(written["scope"], "ephemeral");
        let read: ChatMessage = serde_json::from_value(written).unwrap();
        assert_eq!(read, ephemeral);
        let older: ChatMessage = serde_json::from_value(plain).unwrap();
        assert_eq!(older.scope, None);
    }

    #[test]
    fn a_start_result_names_the_task_a_message_joined_and_omits_it_otherwise() {
        let joined = ChatSessionStartResult {
            session_id: "s".into(),
            next_cursor: 0,
            status: ChatSessionStatus::Running,
            joined_task: Some("task-1".into()),
        };
        let value = serde_json::to_value(&joined).unwrap();
        assert_eq!(value["joined_task"], "task-1");
        let started = ChatSessionStartResult {
            joined_task: None,
            ..joined
        };
        let value = serde_json::to_value(&started).unwrap();
        assert!(value.get("joined_task").is_none(), "{value}");
        let old: ChatSessionStartResult = serde_json::from_value(
            serde_json::json!({"session_id": "s", "next_cursor": 0, "status": "running"}),
        )
        .unwrap();
        assert_eq!(old.joined_task, None);
    }

    #[test]
    fn chat_content_delta_remains_compatible_with_old_clients() {
        let delta = ChatCompletionDelta {
            request_id: 7,
            reasoning: String::new(),
            content: "answer".into(),
            retry: None,
        };
        let serialized = serde_json::to_value(delta).unwrap();
        assert_eq!(serialized["reasoning"], "");
        assert_eq!(serialized["content"], "answer");

        let old_delta: ChatCompletionDelta = serde_json::from_value(serde_json::json!({
            "request_id": 7,
            "reasoning": "thought"
        }))
        .unwrap();
        assert!(old_delta.content.is_empty());
        assert!(old_delta.retry.is_none());

        let retry = ChatRetryStatus {
            attempt: 2,
            max_attempts: 6,
            delay_ms: 2_000,
            kind: ProviderErrorKind::Network,
            message: "network error".into(),
            reset_partial: true,
        };
        let stream: ChatStreamDelta = serde_json::from_value(serde_json::json!({
            "content": "legacy",
            "unknown_optional_field": true
        }))
        .unwrap();
        assert_eq!(stream, ChatStreamDelta::content("legacy"));
        let encoded = serde_json::to_value(ChatStreamDelta::retry(retry.clone())).unwrap();
        assert_eq!(encoded["retry"]["attempt"], 2);
        assert_eq!(
            serde_json::from_value::<ChatStreamDelta>(encoded)
                .unwrap()
                .retry,
            Some(retry)
        );
    }

    #[test]
    fn chat_completion_round_trips_tool_values() {
        let params = ChatCompletionParams {
            profile_name: Some("build".into()),
            messages: vec![ChatMessage::assistant_with_tool_calls(
                "checking",
                vec![ToolCall {
                    id: "call-1".into(),
                    name: "read_file".into(),
                    args: serde_json::json!({ "path": "src/main.rs" }),
                }],
            )],
            system_prompt: Some("fallback".into()),
            tools: vec![ToolDef {
                name: "read_file".into(),
                description: "Read a file".into(),
                input_schema: serde_json::json!({ "type": "object" }),
                is_destructive: false,
            }],
            request_context: LlmRequestContext::default(),
        };

        let decoded: ChatCompletionParams =
            serde_json::from_value(serde_json::to_value(params).unwrap()).unwrap();

        assert_eq!(decoded.profile_name.as_deref(), Some("build"));
        assert_eq!(decoded.messages[0].tool_calls[0].name, "read_file");
        assert_eq!(decoded.tools[0].name, "read_file");
    }

    #[test]
    fn a_heartbeat_frame_is_pinned_and_told_from_a_delta() {
        let frame = ChatSessionHeartbeatFrame {
            request_id: 7,
            heartbeat: HEARTBEAT_INTERVAL_SECS,
        };
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value, serde_json::json!({"request_id": 7, "heartbeat": 15}));
        assert_eq!(
            serde_json::from_value::<ChatSessionHeartbeatFrame>(value.clone()).unwrap(),
            frame
        );
        assert!(ChatSessionHeartbeatFrame::is_heartbeat(&value));
        let delta =
            serde_json::json!({"request_id": 7, "session_id": "s", "cursor": 0, "heartbeat": 1});
        assert!(!ChatSessionHeartbeatFrame::is_heartbeat(&delta));
        let run = serde_json::json!({"request_id": 7, "run_id": "s", "cursor": 0, "heartbeat": 1});
        assert!(!ChatSessionHeartbeatFrame::is_heartbeat(&run));
        assert_eq!(EVENT_HEARTBEAT, "heartbeat");
    }

    #[test]
    fn chat_session_delta_frame_round_trips_cursor_and_request() {
        let frame = ChatSessionDeltaFrame {
            request_id: 11,
            delta: ChatSessionDelta {
                session_id: "session-1".into(),
                cursor: 4,
                reasoning: String::new(),
                content: "answer".into(),
                retry: None,
                event: None,
            },
        };

        let encoded = serde_json::to_value(&frame).unwrap();
        assert_eq!(encoded["request_id"], 11);
        assert_eq!(encoded["session_id"], "session-1");
        assert_eq!(encoded["cursor"], 4);
        let decoded: ChatSessionDeltaFrame = serde_json::from_value(encoded).unwrap();
        assert_eq!(
            serde_json::to_value(&decoded.delta).unwrap(),
            serde_json::to_value(&frame.delta).unwrap()
        );
    }

    #[test]
    fn direct_user_requests_exclude_generated_user_role_messages() {
        assert!(ChatMessage::user("request").is_direct_user_request());
        assert!(
            ChatMessage {
                role: ChatRole::User,
                content: "legacy".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_call_id: None,
                tool_calls: Vec::new(),
                trust: ContextTrust::Legacy,
                source: None,
                scope: None,
            }
            .is_direct_user_request()
        );
        assert!(
            !ChatMessage::untrusted_user("file", "repository_file:README.md")
                .is_direct_user_request()
        );
        assert!(
            !ChatMessage::user_instruction("delegate", "generated_agent_delegation")
                .is_direct_user_request()
        );
        let mut mislabeled = ChatMessage::untrusted_user("file", "user_request");
        assert!(!mislabeled.is_direct_user_request());
        mislabeled.trust = ContextTrust::UserInstruction;
        assert!(mislabeled.is_direct_user_request());
    }
}
