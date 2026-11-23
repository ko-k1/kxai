//! Wire contracts for conversations the daemon keeps (ADR-0015).
//!
//! WHY: a conversation used to live in each client, which sent it back as
//! `history` with every turn. The daemon now stores it, so a turn carries only
//! what is new, and any client can list, read, and continue it.

use serde::{Deserialize, Serialize};

use crate::agent_loop::{ChatFailedTurn, ReasoningEffort};
use crate::chat::ChatMessage;
use koteli_shared::context::LlmCallTelemetry;

/// How a conversation's last turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationOutcome {
    /// A turn is running now.
    Running,
    /// The turn finished normally.
    Completed,
    /// The turn failed and was rolled back; `retry_available` says whether
    /// it can be replayed.
    Failed,
    /// A client interrupted the turn.
    Cancelled,
    /// The daemon stopped while the turn ran.
    Interrupted,
}

/// What a prompt does while no client can answer it (ADR-0015 Decision 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnattendedMode {
    /// A prompt waits for a human.
    Wait,
    /// No prompt waits: each is answered by policy.
    Automate,
}

/// One conversation as `conversation.list` reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub conversation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// RFC 3339.
    pub created_at: String,
    /// RFC 3339.
    pub updated_at: String,
    pub message_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<ConversationOutcome>,
    /// The last turn failed, was cancelled, or was interrupted, and can be
    /// replayed with `conversation.send` and `retry`.
    #[serde(default)]
    pub retry_available: bool,
    /// Absent: the daemon's configured default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<UnattendedMode>,
    /// The stored record's size on disk.
    #[serde(default)]
    pub size_bytes: u64,
    /// The prompt the running turn waits on a human for (a tool name,
    /// `merge_unverified`, or `ask_human`); absent when nothing waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaiting: Option<String>,
}

/// `conversation.list` result, most recently updated first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConversationListResult {
    #[serde(default)]
    pub conversations: Vec<ConversationSummary>,
    /// Records the daemon could not read (an unknown version or a damaged
    /// file), by conversation id, with why. Kept, never rewritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<ConversationUnreadable>,
}

/// A stored record `conversation.list` skipped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationUnreadable {
    pub conversation_id: String,
    pub reason: String,
}

/// `conversation.create` parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConversationCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<UnattendedMode>,
}

/// Names one conversation (`conversation.delete`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationIdParams {
    pub conversation_id: String,
}

/// `conversation.rename` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationRenameParams {
    pub conversation_id: String,
    pub title: String,
}

/// `conversation.delete` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationDeletedResult {
    pub deleted: bool,
}

/// `conversation.get` parameters: one page of messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationGetParams {
    pub conversation_id: String,
    /// Index of the first message returned.
    #[serde(default)]
    pub offset: u64,
    /// At most this many messages; absent or above the daemon's cap, the cap
    /// ([`CONVERSATION_PAGE_MAX`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// The most messages one `conversation.get` returns.
pub const CONVERSATION_PAGE_MAX: u64 = 500;

/// `conversation.get` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationGetResult {
    pub summary: ConversationSummary,
    /// Messages `offset..offset + messages.len()` of `summary.message_count`.
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    pub offset: u64,
    /// The turn a retry replays, when one is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_turn: Option<ChatFailedTurn>,
}

/// `conversation.send` parameters: a turn on a stored conversation.
///
/// WHY no `history`: the daemon holds the conversation and supplies it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConversationSendParams {
    pub conversation_id: String,
    /// As [`crate::ChatAgentStartParams::root`].
    pub root: String,
    /// This turn's messages. Ignored when `retry` is set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<ChatMessage>,
    /// Replay the stored failed turn instead of running `messages`.
    #[serde(default)]
    pub retry: bool,
    /// Agent profile; absent, the conversation's stored choice, then the
    /// configured default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// As [`crate::ChatAgentStartParams::model_profile`]; absent, the stored
    /// choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_profile: Option<String>,
    /// Absent, the stored choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub allow_destructive: bool,
    #[serde(default)]
    pub interactive_input: bool,
    /// Sets the conversation's unattended mode from this turn on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<UnattendedMode>,
}

/// `conversation.compact` parameters: replace a stored conversation's older
/// turns with one summary message, cut between whole turns.
///
/// WHY the caller sizes it: the target depends on what the caller sends with
/// every turn (its system prompt and tool definitions) and on its compaction
/// settings, which the daemon does not know.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationCompactParams {
    pub conversation_id: String,
    /// Keep at most about this many tokens after the cut; absent, keep about
    /// the last five messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_tokens: Option<u64>,
    /// The context window of the model the conversation runs on, which
    /// sizes the summary; absent, a 1000-token summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// The number of messages the caller holds: the compaction is refused
    /// (`Conflict`) when the stored conversation has a different number, so
    /// a caller never applies a summary of messages it does not show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_message_count: Option<u64>,
}

/// `conversation.compact` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationCompactResult {
    pub summary: ConversationSummary,
    /// The messages the summary replaced, from the start; 0 when nothing was
    /// compacted.
    #[serde(default)]
    pub removed_messages: u64,
    /// The summary message's text, when the conversation was compacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_text: Option<String>,
    /// `llm`, or `local_fallback` when the model's summary failed or did not
    /// shrink the context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Why nothing was compacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Tokens the summary's model call spent.
    #[serde(default)]
    pub token_usage: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<LlmCallTelemetry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_carries_no_history_and_defaults_what_it_omits() {
        let params: ConversationSendParams = serde_json::from_value(serde_json::json!({
            "conversation_id": "c1",
            "root": ".",
            "messages": [{"role": "user", "content": "hi"}],
        }))
        .unwrap();

        assert_eq!(params.messages.len(), 1);
        assert!(!params.retry);
        assert!(params.profile.is_none());
        assert!(params.unattended.is_none());
        let encoded = serde_json::to_value(&params).unwrap();
        assert!(encoded.get("history").is_none(), "{encoded}");
    }

    #[test]
    fn outcomes_and_modes_keep_their_snake_case_spelling() {
        let outcomes = [
            (ConversationOutcome::Running, "running"),
            (ConversationOutcome::Completed, "completed"),
            (ConversationOutcome::Failed, "failed"),
            (ConversationOutcome::Cancelled, "cancelled"),
            (ConversationOutcome::Interrupted, "interrupted"),
        ];
        for (outcome, spelling) in outcomes {
            assert_eq!(serde_json::to_value(outcome).unwrap(), spelling);
        }
        assert_eq!(serde_json::to_value(UnattendedMode::Wait).unwrap(), "wait");
        assert_eq!(
            serde_json::to_value(UnattendedMode::Automate).unwrap(),
            "automate"
        );
        assert!(serde_json::from_value::<UnattendedMode>("never".into()).is_err());
    }
}
