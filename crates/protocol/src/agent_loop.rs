//! Wire contracts for a daemon-owned conversational agent turn.
//!
//! WHY: `koteli_core::chat::ChatEvent` carries a `oneshot::Sender` for
//! confirmation replies, so it cannot cross a connection. These types are its
//! serializable twin: the confirmation sender stays parked in the daemon and
//! the client answers by id over [`crate::RpcMethod::ChatAgentConfirm`].

use koteli_shared::context::LlmCallTelemetry;
use serde::{Deserialize, Serialize};

use crate::chat::{ChatFailure, ChatMessage, ChatRetryStatus};

/// How a client answered a daemon-held confirmation request.
///
/// Mirrors `koteli_core::chat::ConfirmationAction`; the daemon translates back
/// before resolving the parked sender.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ChatConfirmationAction {
    /// Run this call only.
    AllowOnce,
    /// Run this call and stop asking for the rest of the session.
    AllowSession,
    /// Run this call and stop asking within the same directory.
    AllowDir,
    /// Refuse and hand the agent a message instead of a result.
    AskAgent { message: String },
    /// Refuse the call.
    Deny,
}

/// One observable step of a daemon-run agent turn.
///
/// The variants track `koteli_core::chat::ChatEvent` so a client renders the
/// daemon loop exactly as it rendered its own.
/// Not `PartialEq`: the `Error` payload wraps `LLMError`, which does not
/// compare, and `ToolCallMade` carries free-form JSON. Tests compare encoded
/// frames instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ChatAgentEvent {
    /// A provider call is being retried.
    Retry(ChatRetryStatus),
    /// Assistant text, streamed.
    Token { text: String },
    /// Reasoning text, streamed.
    ThoughtDelta { text: String },
    /// A reasoning block finished, with how long it took.
    ThoughtCompleted { text: String, duration_ms: u64 },
    /// The model asked for a tool.
    ToolCallMade {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    /// A tool returned output.
    ToolSuccess { id: String, output: String },
    /// A tool failed.
    ToolError {
        id: String,
        name: String,
        error: String,
    },
    /// A destructive call is parked until the client answers with
    /// [`ChatConfirmationAction`] quoting `id`.
    ConfirmRequest {
        id: String,
        name: String,
        details: String,
    },
    /// Cumulative tokens consumed by the turn.
    TokenUsage { tokens: u64 },
    /// A provider call finished, with its context manifest and usage.
    LlmCallCompleted(Box<LlmCallTelemetry>),
    /// The conversation is approaching the context window.
    ContextWarning { estimated_tokens: u64, percent: u8 },
    /// The turn finished normally.
    Done,
    /// The turn ended in a failure.
    Error(ChatFailure),
}

/// Parameters for starting a daemon-run agent turn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatAgentStartParams {
    /// Conversation this turn belongs to, used to resolve and cancel it.
    pub conversation_id: String,
    /// Workspace the daemon's tools operate on.
    ///
    /// WHY: the daemon serves clients from any directory, so the turn names
    /// its own root instead of inheriting the daemon's working directory.
    pub root: String,
    /// Full turn to append, including any attachment messages.
    pub messages: Vec<ChatMessage>,
    /// Named agent profile, or the configured default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// System prompt override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Run destructive tools without asking.
    #[serde(default)]
    pub allow_destructive: bool,
}

/// Parameters answering one parked confirmation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAgentConfirmParams {
    pub session_id: String,
    /// `id` from the [`ChatAgentEvent::ConfirmRequest`] being answered.
    pub confirmation_id: String,
    pub action: ChatConfirmationAction,
}

/// Result of answering a confirmation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAgentConfirmResult {
    /// False when the request already timed out, was answered, or never
    /// existed, so a client can stop waiting on a turn that moved on.
    pub delivered: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a peer sees on the wire.
    fn encoded(event: &ChatAgentEvent) -> serde_json::Value {
        serde_json::to_value(event).unwrap()
    }

    /// Encode, decode, and re-encode.
    ///
    /// WHY: `ChatAgentEvent` cannot derive `PartialEq`, so a round-trip is
    /// asserted on the wire form rather than on the value.
    fn reencoded(event: &ChatAgentEvent) -> serde_json::Value {
        let json = serde_json::to_string(event).unwrap();
        let decoded: ChatAgentEvent = serde_json::from_str(&json).unwrap();
        serde_json::to_value(decoded).unwrap()
    }

    #[test]
    fn a_confirm_request_survives_the_wire_without_a_reply_channel() {
        let event = ChatAgentEvent::ConfirmRequest {
            id: "c1".into(),
            name: "write_file".into(),
            details: "src/lib.rs".into(),
        };

        let wire = reencoded(&event);

        assert_eq!(wire, encoded(&event));
        // The id is the whole reply address: the sender stays in the daemon.
        assert_eq!(wire["id"], "c1");
    }

    #[test]
    fn tool_calls_preserve_their_argument_json() {
        let event = ChatAgentEvent::ToolCallMade {
            id: "t1".into(),
            name: "read_file".into(),
            args: serde_json::json!({ "path": "src/lib.rs", "limit": 20 }),
        };

        let wire = reencoded(&event);

        assert_eq!(wire, encoded(&event));
        assert_eq!(wire["args"]["limit"], 20);
    }

    #[test]
    fn every_variant_is_tagged_so_clients_can_match_exhaustively() {
        let variants = [
            ChatAgentEvent::Token { text: "hi".into() },
            ChatAgentEvent::ThoughtDelta { text: "hm".into() },
            ChatAgentEvent::ThoughtCompleted {
                text: "done".into(),
                duration_ms: 12,
            },
            ChatAgentEvent::ToolSuccess {
                id: "t1".into(),
                output: "ok".into(),
            },
            ChatAgentEvent::ToolError {
                id: "t1".into(),
                name: "bash".into(),
                error: "boom".into(),
            },
            ChatAgentEvent::TokenUsage { tokens: 10 },
            ChatAgentEvent::ContextWarning {
                estimated_tokens: 900,
                percent: 90,
            },
            ChatAgentEvent::Done,
        ];

        for event in &variants {
            let wire = encoded(event);
            assert!(
                wire.get("event")
                    .and_then(serde_json::Value::as_str)
                    .is_some(),
                "{event:?} must carry an `event` tag"
            );
            assert_eq!(reencoded(event), wire);
        }
    }

    #[test]
    fn a_confirmation_action_carries_its_ask_agent_message() {
        let action = ChatConfirmationAction::AskAgent {
            message: "use a temp file".into(),
        };
        let json = serde_json::to_string(&action).unwrap();

        let decoded: ChatConfirmationAction = serde_json::from_str(&json).unwrap();

        assert_eq!(decoded, action);
    }

    #[test]
    fn start_params_omit_absent_optional_fields() {
        let params = ChatAgentStartParams {
            conversation_id: "conv".into(),
            root: ".".into(),
            messages: Vec::new(),
            profile: None,
            system_prompt: None,
            allow_destructive: false,
        };

        let json = serde_json::to_value(&params).unwrap();

        assert!(json.get("profile").is_none());
        assert!(json.get("system_prompt").is_none());
    }
}
