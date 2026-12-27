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
pub enum SessionOutcome {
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
pub struct SessionSummary {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// RFC 3339.
    pub created_at: String,
    /// RFC 3339.
    pub updated_at: String,
    pub message_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<SessionOutcome>,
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
    /// "Allow for this session" was answered to a destructive tool's
    /// confirmation: every turn of the session runs destructive tools
    /// unasked until `conversation.permissions` revokes it. Absent: asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive_allowed: bool,
}

/// `conversation.list` result, most recently updated first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionListResult {
    #[serde(default)]
    pub sessions: Vec<SessionSummary>,
    /// Records the daemon could not read (an unknown version or a damaged
    /// file), by conversation id, with why. Kept, never rewritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<SessionUnreadable>,
}

/// A stored record `conversation.list` skipped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionUnreadable {
    pub session_id: String,
    pub reason: String,
}

/// `conversation.create` parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<UnattendedMode>,
}

/// `session.fork` parameters: the session to copy, and the copy's title.
///
/// WHY no prompt: the client sends the fork's first turn with
/// `session.send`, its idempotency key and attach included, so there is one
/// way to start a turn (ADR-0022 Decision 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionForkParams {
    pub session_id: String,
    /// Absent or blank: the source's title, marked as a fork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// One earlier question and answer of a side panel, sent with the next
/// question so a follow-up reads what it follows (I-094).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideQuestionExchange {
    pub question: String,
    pub answer: String,
}

/// `session.steer` parameters: a message for the session's running turn.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionSteerParams {
    pub session_id: String,
    /// The sender's name for the message, which
    /// [`crate::ChatAgentEvent::MessageJoined`] repeats when it joins.
    ///
    /// WHY the client's: the event can arrive before this request's reply.
    pub id: String,
    /// The message as a turn's `messages` would carry it: the request and
    /// its attachments.
    pub messages: Vec<ChatMessage>,
}

/// `session.steer` result: the message was taken, and by what.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSteerResult {
    pub joined: SteerJoined,
    /// The running task whose worker took the message, when `joined` is
    /// [`SteerJoined::Task`] and one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined_task: Option<String>,
}

/// What took a message sent into a running turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerJoined {
    /// It joins the turn before its next model call;
    /// [`crate::ChatAgentEvent::MessageJoined`] says when.
    #[default]
    Turn,
    /// The turn's delegated work took it, as a message sent to the session
    /// would be (I-063): a running task's worker, or, for a control word,
    /// a notice on the session. It never joins the turn.
    Task,
}

/// `session.side_question` parameters (I-094, ADR-0022 Decisions 1 and 2):
/// the session asked about, the question, and the same panel's earlier
/// exchanges, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSideQuestionParams {
    pub session_id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<SideQuestionExchange>,
}

/// `session.side_question` result, after the answer's deltas
/// ([`crate::ChatCompletionDelta`] frames naming the request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSideQuestionResult {
    /// The whole answer; a tool call the model wrote is shown in it as
    /// text, never run.
    pub answer: String,
    #[serde(default)]
    pub token_usage: u64,
}

/// Names one conversation (`conversation.delete`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionIdParams {
    pub session_id: String,
}

/// `conversation.rename` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRenameParams {
    pub session_id: String,
    pub title: String,
}

/// `conversation.permissions` parameters: the session's standing
/// permissions, as they should be from now on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPermissionsParams {
    pub session_id: String,
    /// `false` revokes an "allow for this session": the next destructive
    /// tool call asks again.
    pub destructive_allowed: bool,
}

/// `conversation.delete` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDeletedResult {
    pub deleted: bool,
}

/// `conversation.get` parameters: one page of messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMessagesParams {
    pub session_id: String,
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
pub struct SessionMessagesResult {
    pub summary: SessionSummary,
    /// Messages `offset..offset + messages.len()` of `summary.message_count`.
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    pub offset: u64,
    /// The turn a retry replays, when one is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_turn: Option<ChatFailedTurn>,
    /// The turns `session.undo` can be asked to take back, oldest first: the
    /// session's last ones. Absent from a daemon that names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<SessionTurn>,
}

/// One turn of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTurn {
    /// The turn's run, as `session.undo` names it.
    pub run_id: String,
    /// How many messages the session held when it began.
    pub start: u64,
}

/// `conversation.send` parameters: a turn on a stored conversation.
///
/// WHY no `history`: the daemon holds the conversation and supplies it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionSendParams {
    pub session_id: String,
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
    /// As [`crate::ChatAgentStartParams::model`]; absent, the stored choice.
    /// Naming one of `model` and `model_profile` replaces the other's
    /// stored choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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
    /// A skill the user ran with `/<name>`, as on a started turn
    /// (ADR-0020). An older daemon ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
}

/// `conversation.compact` parameters: replace a stored conversation's older
/// turns with one summary message, cut between whole turns.
///
/// WHY the caller sizes it: the target depends on what the caller sends with
/// every turn (its system prompt and tool definitions) and on its compaction
/// settings, which the daemon does not know.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCompactParams {
    pub session_id: String,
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
pub struct SessionCompactResult {
    pub summary: SessionSummary,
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

// The names before 2026-12, kept for one migration release
// (`docs/migrations/2026-12-session-namespace.md`). The types they name speak
// the `session.*` shape (`session_id`, `sessions`); the old method names'
// shape is `crate::session_wire`'s to produce.
#[deprecated(
    note = "renamed to SessionOutcome; removed after the session namespace migration release"
)]
pub type ConversationOutcome = SessionOutcome;
#[deprecated(
    note = "renamed to SessionSummary; removed after the session namespace migration release"
)]
pub type ConversationSummary = SessionSummary;
#[deprecated(
    note = "renamed to SessionListResult; removed after the session namespace migration release"
)]
pub type ConversationListResult = SessionListResult;
#[deprecated(
    note = "renamed to SessionUnreadable; removed after the session namespace migration release"
)]
pub type ConversationUnreadable = SessionUnreadable;
#[deprecated(
    note = "renamed to SessionCreateParams; removed after the session namespace migration release"
)]
pub type ConversationCreateParams = SessionCreateParams;
#[deprecated(
    note = "renamed to SessionIdParams; removed after the session namespace migration release"
)]
pub type ConversationIdParams = SessionIdParams;
#[deprecated(
    note = "renamed to SessionRenameParams; removed after the session namespace migration release"
)]
pub type ConversationRenameParams = SessionRenameParams;
#[deprecated(
    note = "renamed to SessionPermissionsParams; removed after the session namespace migration release"
)]
pub type ConversationPermissionsParams = SessionPermissionsParams;
#[deprecated(
    note = "renamed to SessionDeletedResult; removed after the session namespace migration release"
)]
pub type ConversationDeletedResult = SessionDeletedResult;
#[deprecated(
    note = "renamed to SessionMessagesParams; removed after the session namespace migration release"
)]
pub type ConversationGetParams = SessionMessagesParams;
#[deprecated(
    note = "renamed to SessionMessagesResult; removed after the session namespace migration release"
)]
pub type ConversationGetResult = SessionMessagesResult;
#[deprecated(
    note = "renamed to SessionSendParams; removed after the session namespace migration release"
)]
pub type ConversationSendParams = SessionSendParams;
#[deprecated(
    note = "renamed to SessionCompactParams; removed after the session namespace migration release"
)]
pub type ConversationCompactParams = SessionCompactParams;
#[deprecated(
    note = "renamed to SessionCompactResult; removed after the session namespace migration release"
)]
pub type ConversationCompactResult = SessionCompactResult;

#[cfg(test)]
mod tests {
    use super::*;

    /// A caller still on the old names compiles, warned, and gets the
    /// session types, which speak `session_id`.
    #[test]
    #[allow(deprecated)]
    fn the_old_names_still_name_the_session_types() {
        let summary: ConversationSummary = serde_json::from_value(serde_json::json!({
            "session_id": "s1", "created_at": "", "updated_at": "", "message_count": 0
        }))
        .unwrap();
        let listed: ConversationListResult = SessionListResult {
            sessions: vec![summary],
            unreadable: Vec::new(),
        };
        let same: SessionListResult = listed;
        assert_eq!(same.sessions[0].session_id, "s1");
    }

    /// `destructive_allowed` is absent from an older daemon's summary and
    /// reads as asked; it is written only when set, under that name.
    #[test]
    fn a_summary_names_a_kept_allow_only_when_there_is_one() {
        let older: SessionSummary = serde_json::from_value(serde_json::json!({
            "session_id": "c1", "created_at": "", "updated_at": "", "message_count": 0
        }))
        .unwrap();
        assert!(!older.destructive_allowed);
        assert!(
            serde_json::to_value(&older)
                .unwrap()
                .get("destructive_allowed")
                .is_none()
        );

        let allowed = SessionSummary {
            destructive_allowed: true,
            ..older
        };
        assert_eq!(
            serde_json::to_value(&allowed).unwrap()["destructive_allowed"],
            serde_json::json!(true)
        );
        let params: SessionPermissionsParams = serde_json::from_value(serde_json::json!({
            "session_id": "c1", "destructive_allowed": false
        }))
        .unwrap();
        assert!(!params.destructive_allowed);
        assert!(
            serde_json::from_value::<SessionPermissionsParams>(
                serde_json::json!({"session_id": "c1"})
            )
            .is_err(),
            "a revoke must say what it sets"
        );
    }

    #[test]
    fn a_send_carries_no_history_and_defaults_what_it_omits() {
        let params: SessionSendParams = serde_json::from_value(serde_json::json!({
            "session_id": "c1",
            "root": ".",
            "messages": [{"role": "user", "content": "hi"}],
        }))
        .unwrap();

        assert_eq!(params.messages.len(), 1);
        assert!(!params.retry);
        assert!(params.profile.is_none());
        assert!(params.unattended.is_none());
        assert!(params.skill.is_none());
        let encoded = serde_json::to_value(&params).unwrap();
        assert!(encoded.get("history").is_none(), "{encoded}");
        assert!(encoded.get("skill").is_none(), "{encoded}");
    }

    #[test]
    fn a_send_carries_the_skill_the_user_ran() {
        let params: SessionSendParams = serde_json::from_value(serde_json::json!({
            "session_id": "c1",
            "root": ".",
            "skill": "release",
        }))
        .unwrap();
        assert_eq!(params.skill.as_deref(), Some("release"));
        assert_eq!(serde_json::to_value(&params).unwrap()["skill"], "release");
    }

    #[test]
    fn outcomes_and_modes_keep_their_snake_case_spelling() {
        let outcomes = [
            (SessionOutcome::Running, "running"),
            (SessionOutcome::Completed, "completed"),
            (SessionOutcome::Failed, "failed"),
            (SessionOutcome::Cancelled, "cancelled"),
            (SessionOutcome::Interrupted, "interrupted"),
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
