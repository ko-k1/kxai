//! Wire contracts for a daemon-owned conversational agent turn.
//!
//! WHY: `koteli_core::chat::ChatEvent` carries a `oneshot::Sender` for
//! confirmation replies, so it cannot cross a connection. These types are its
//! serializable twin: the confirmation sender stays parked in the daemon and
//! the client answers by id over [`crate::RpcMethod::ChatAgentConfirm`].

use koteli_shared::context::{ContextManifest, LlmCallTelemetry};
use koteli_shared::id::TaskId;
pub use koteli_shared::reasoning::ReasoningEffort;
use serde::{Deserialize, Serialize};

use crate::chat::{ChatFailure, ChatMessage, ChatRetryStatus};

/// `request_context.purpose` of a session running a daemon agent turn.
///
/// WHY: `chat_session.resolve` reports sessions of every kind; a client that
/// follows agent turns tells them apart from plain completions by this tag.
pub const CHAT_AGENT_PURPOSE: &str = "chat_agent";

/// The start of the id of a tool call a routed turn made without a model
/// (`[router] mode = "decide"`, I-066): that turn's reply is the tool's
/// result, so a client need not show a failed result twice (I-082 F22).
///
/// WHY still here: daemons since I-087 S2 make no such call, as every
/// message reaches the model, but a client still meets an older daemon's.
pub const ROUTED_CALL_ID_PREFIX: &str = "routed-";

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
    /// Run this call only, as `AllowOnce`: what a client before 0.2.0-rc.4
    /// may still answer. No prompt offers it since T-510.
    AllowDir,
    /// Refuse and hand the agent a message instead of a result.
    AskAgent { message: String },
    /// Refuse the call.
    Deny,
}

/// One observable step of a daemon-run agent turn.
///
/// The variants track `koteli_core::chat::ChatEvent` so a client renders the
/// daemon loop exactly as it rendered its own; [`ChatAgentEvent::Transcript`]
/// is the one daemon-originated addition.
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
    /// A running tool's newest output tail.
    ///
    /// Display-only, like the core event it mirrors: the final
    /// [`ChatAgentEvent::ToolSuccess`] carries the authoritative result.
    ToolOutput {
        id: String,
        text: String,
        #[serde(default)]
        total_lines: u64,
    },
    /// A tool failed.
    ToolError {
        id: String,
        name: String,
        error: String,
    },
    /// A delegated sub-agent reported progress while its tool call runs.
    ///
    /// WHY: the serializable twin of `koteli_core::chat::ChatEvent::ToolProgress`.
    /// Display-only like its core counterpart: rendered under the running tool
    /// call, never stored in the conversation history.
    ToolProgress {
        task_id: TaskId,
        text: String,
        /// The tool call the line belongs to, so concurrent delegations each
        /// show their own progress. Absent from older daemons.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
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
    /// The whole conversation as the daemon holds it once the turn ends, tool
    /// calls and results included.
    ///
    /// WHY: the daemon turn is stateless, so the client carries the
    /// conversation into the next turn. Rebuilding it from streamed text would
    /// drop every tool result and fuse the text of separate provider calls;
    /// this is the exact history to send back.
    ///
    /// Published on failure too: `messages` is then the conversation after the
    /// agent rolled the turn back, and `failed_turn` says how to retry it.
    /// INVARIANT: published before [`ChatAgentEvent::Done`] and before the
    /// session's terminal state, so a client that sees the end has this.
    Transcript {
        messages: Vec<ChatMessage>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failed_turn: Option<ChatFailedTurn>,
    },
    /// The turn finished normally.
    Done,
    /// The turn ended in a failure.
    Error(ChatFailure),
    /// The messages that started the turn, and which client sent them
    /// (ADR-0015 Decision 5): the first event of a turn, so every client on
    /// the conversation shows what was asked. Sent only to attachments that
    /// name [`EVENT_USER_MESSAGE`].
    UserMessage {
        messages: Vec<ChatMessage>,
        /// The daemon's label for the sending connection (`client-<n>`,
        /// `http`, or `in-process`); it names no person.
        by_client: String,
    },
    /// A message sent into the running turn (`session.steer`) joined it here,
    /// before the model call that reads it. Sent only to attachments that
    /// name [`EVENT_MESSAGE_JOINED`].
    MessageJoined {
        /// The sender's name for it, from `session.steer`.
        id: String,
        messages: Vec<ChatMessage>,
        /// As [`ChatAgentEvent::UserMessage`]'s.
        by_client: String,
    },
    /// Something the daemon asks a human, in one typed shape (ADR-0015
    /// Decision 6). Sent only to attachments that name [`EVENT_PROMPT`];
    /// every other one gets the same prompt as
    /// [`ChatAgentEvent::ConfirmRequest`]. Answered with `chat_agent.confirm`
    /// quoting `id`; text is `ChatConfirmationAction::AskAgent`.
    Prompt {
        id: String,
        kind: PromptKind,
        /// One line naming what is asked.
        title: String,
        details: String,
        /// The answers that apply, in the order to offer them.
        answers: Vec<PromptAnswer>,
        /// A text answer is accepted (`AskAgent { message }`).
        accepts_text: bool,
    },
    /// A prompt was settled, so every other client closes it (ADR-0015
    /// Decision 5). Sent only to attachments that name
    /// [`EVENT_PROMPT_RESOLVED`].
    PromptResolved {
        /// The [`ChatAgentEvent::ConfirmRequest`] id it settles. An
        /// automated answer settles a prompt no client was shown.
        id: String,
        /// The tool, or `merge_unverified` / `ask_human`, as asked.
        name: String,
        /// The answer; absent when nobody answered in time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<ChatConfirmationAction>,
        /// Who answered: a client label as in
        /// [`ChatAgentEvent::UserMessage`], or `automation`; absent when the
        /// prompt expired.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by_client: Option<String>,
    },
}

/// What a [`ChatAgentEvent::Prompt`] asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PromptKind {
    /// May the turn run this tool call?
    ToolPermission { tool: String },
    /// May a delegated task's change merge without full verification?
    MergeGate { task_id: String },
    /// A worker on a delegated task asks a question.
    WorkerQuestion { task_id: String },
}

/// One answer a [`ChatAgentEvent::Prompt`] offers, as the
/// `ChatConfirmationAction` without a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptAnswer {
    AllowOnce,
    AllowSession,
    /// Offered only by a daemon before 0.2.0-rc.4 (T-510).
    AllowDir,
    Deny,
}

impl PromptAnswer {
    /// The confirmation action that gives this answer.
    pub fn action(self) -> ChatConfirmationAction {
        match self {
            Self::AllowOnce => ChatConfirmationAction::AllowOnce,
            Self::AllowSession => ChatConfirmationAction::AllowSession,
            Self::AllowDir => ChatConfirmationAction::AllowDir,
            Self::Deny => ChatConfirmationAction::Deny,
        }
    }
}

/// The name that asks `chat_session.attach` for [`ChatAgentEvent::Prompt`].
pub const EVENT_PROMPT: &str = "prompt";

/// The name that asks `chat_session.attach` for
/// [`ChatAgentEvent::UserMessage`].
pub const EVENT_USER_MESSAGE: &str = "user_message";
/// The name that asks `chat_session.attach` for
/// [`ChatAgentEvent::MessageJoined`].
pub const EVENT_MESSAGE_JOINED: &str = "message_joined";
/// The name that asks `chat_session.attach` for
/// [`ChatAgentEvent::PromptResolved`].
pub const EVENT_PROMPT_RESOLVED: &str = "prompt_resolved";
/// Who [`ChatAgentEvent::PromptResolved`] names when unattended automation
/// answered.
pub const BY_AUTOMATION: &str = "automation";

impl ChatAgentEvent {
    /// The name an attachment must list to receive this event, for the
    /// events an older client could not decode; `None` for every other.
    ///
    /// WHY: a client fails a whole frame on an unknown variant, so newer
    /// events reach only the attachments that asked for them.
    pub fn opt_in_name(&self) -> Option<&'static str> {
        match self {
            Self::UserMessage { .. } => Some(EVENT_USER_MESSAGE),
            Self::MessageJoined { .. } => Some(EVENT_MESSAGE_JOINED),
            Self::Prompt { .. } => Some(EVENT_PROMPT),
            Self::PromptResolved { .. } => Some(EVENT_PROMPT_RESOLVED),
            _ => None,
        }
    }
}

/// A turn the agent rolled back, with what a retry needs to replay it.
///
/// Mirrors `koteli_core::chat::FailedTurn`. Offsets index the conversation
/// the turn ran against, so a retry must send that same history back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatFailedTurn {
    /// The turn's own messages, when they were rolled out of history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prepared: Vec<ChatMessage>,
    /// Where the turn began in the conversation.
    pub turn_start: u64,
    /// How much of the conversation survived the failure; greater than
    /// `turn_start` when completed tool work was kept.
    pub checkpoint_len: u64,
    /// False once a tool may have had side effects, so replaying is unsafe.
    pub retry_allowed: bool,
}

/// The agent name that asks for auto mode: no role profile, and the daemon
/// decides each turn's shape (answer it, or delegate the change it asks for).
///
/// WHY a reserved name and not only an absent profile: an absent profile
/// falls back to the conversation's stored choice, so a client that switches
/// a conversation back to auto must be able to say so.
pub const AUTO_AGENT: &str = "auto";

/// Parameters for starting a daemon-run agent turn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatAgentStartParams {
    /// Conversation this turn belongs to, used to resolve and cancel it.
    pub conversation_id: String,
    /// Workspace the daemon's tools operate on: the daemon's project root or a
    /// directory inside it. A relative path resolves against the project root;
    /// anything outside the project is refused.
    ///
    /// WHY: the daemon serves clients from any directory, so the turn names
    /// its own root instead of inheriting the daemon's working directory.
    pub root: String,
    /// The conversation before this turn.
    ///
    /// WHY: kept apart from `messages` so a failure rolls back only this
    /// turn. Sent as one list, the history would count as part of the turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<ChatMessage>,
    /// This turn's messages, including any attachment messages. Ignored when
    /// `retry` is set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<ChatMessage>,
    /// Retry this failed turn against `history` instead of running `messages`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ChatFailedTurn>,
    /// Manifest of the conversation's previous provider call, so the first call
    /// of this turn can report what changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_manifest: Option<ContextManifest>,
    /// Named agent profile, [`AUTO_AGENT`] for auto mode, or the
    /// conversation's stored choice, else the daemon's `default_agent`, when
    /// absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Profile whose model answers the turn instead of `profile`'s: its
    /// provider, model, key, and context window. Tools and prompt stay
    /// `profile`'s, so choosing a model never widens what a turn may do.
    ///
    /// WHY a profile name and not a model id: keys and endpoints stay in the
    /// daemon's configuration and never cross the wire (I-043). A daemon that
    /// reports `AgentProfileEntry::reasoning` honors it; an older one ignores
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_profile: Option<String>,
    /// The model that answers, as `provider/model` (I-082 S9): any model
    /// `model.list` names. It wins over `model_profile`; tools and prompt
    /// stay `profile`'s.
    ///
    /// WHY only names: the daemon finds the provider's key and endpoint
    /// itself (its own provider, `koteli-cli login`, or its environment),
    /// so neither crosses the wire. An older daemon ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Thinking level for the turn's model calls; it must be `off` or one
    /// the answering profile declares (any level for `model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// System prompt override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Run destructive tools without asking.
    #[serde(default)]
    pub allow_destructive: bool,
    /// The turn may run `bash` calls that prompt for input; the TUI answers
    /// them over `chat_agent.input`. Defaults to `false`: CLI and GUI turns
    /// cannot answer, so an interactive request fails fast instead of waiting.
    #[serde(default)]
    pub interactive_input: bool,
    /// Sets the conversation's unattended mode from this turn on, as
    /// [`crate::SessionSendParams::unattended`] does; absent, the stored
    /// choice, then the daemon's default.
    ///
    /// WHY here too: a client's first turn imports its conversation through
    /// this method, and the mode must be settable on that turn. An older
    /// daemon ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<crate::UnattendedMode>,
    /// A skill the user ran with `/<name>` (ADR-0020): the daemon gives
    /// the turn its text, and refuses a name it has no skill for before
    /// any model call.
    ///
    /// WHY the name and not the text: the daemon reads its own skill
    /// folders, a remote one included, and labels the text by whose skill
    /// it is. An older daemon ignores it and runs the message as typed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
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

/// Parameters answering one parked interactive `bash` input request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAgentInputParams {
    /// Conversation the call belongs to, as `chat_agent.start` reported it.
    pub conversation_id: String,
    /// `id` from the [`ChatAgentEvent::ToolCallMade`] for the running call.
    pub call_id: String,
    /// One line of text to type into the command's terminal; a newline is
    /// appended as if the user pressed Enter.
    pub input: String,
}

/// Result of delivering one line of input to an interactive `bash` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAgentInputResult {
    /// False when the call already finished, expired, or never existed, so the
    /// client can stop waiting on it.
    pub delivered: bool,
}

/// Parameters taking back a conversation's last turn's file changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAgentUndoParams {
    pub conversation_id: String,
    /// The turn's session, as `chat_agent.start` returned it.
    pub session_id: String,
}

/// What `chat_agent.undo` took back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAgentUndoResult {
    /// Paths restored, relative to the project root. Empty when the turn
    /// changed nothing or the daemon no longer keeps its changes.
    #[serde(default)]
    pub reverted: Vec<String>,
    /// The turn delegated a coding task; its merged change stays.
    #[serde(default)]
    pub delegated_kept: bool,
    /// The stored conversation was cut to this many messages, taking the
    /// turn out of it too (ADR-0015); absent when the daemon does not know
    /// where the turn began, and the client then holds the only trimmed copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_trimmed_to: Option<u64>,
    /// What the undo could not take back, each said once: a command's
    /// changes made without `git`, a file over the snapshots' cap, or what a
    /// command did to files `.gitignore` or the agent policy hides (I-098
    /// S7). Absent from a daemon that names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_taken_back: Vec<String>,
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
    fn undo_params_and_result_keep_their_wire_names_and_defaults() {
        let params = ChatAgentUndoParams {
            conversation_id: "conv".into(),
            session_id: "s1".into(),
        };
        assert_eq!(
            serde_json::to_value(&params).unwrap(),
            serde_json::json!({ "conversation_id": "conv", "session_id": "s1" })
        );
        let result: ChatAgentUndoResult = serde_json::from_value(serde_json::json!({
            "reverted": ["a.txt"], "delegated_kept": true
        }))
        .unwrap();
        assert_eq!(result.reverted, vec!["a.txt"]);
        assert!(result.delegated_kept);
        // A result that reverted nothing may omit both fields.
        let empty: ChatAgentUndoResult = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, ChatAgentUndoResult::default());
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
            ChatAgentEvent::ToolOutput {
                id: "t1".into(),
                text: "building\n".into(),
                total_lines: 1,
            },
            ChatAgentEvent::ToolError {
                id: "t1".into(),
                name: "bash".into(),
                error: "boom".into(),
            },
            ChatAgentEvent::ToolProgress {
                task_id: TaskId::new(),
                text: "thinking".into(),
                call_id: Some("t1".into()),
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
    fn a_transcript_carries_tool_calls_and_results_across_the_wire() {
        let call = crate::chat::ToolCall {
            id: "t1".into(),
            name: "read_file".into(),
            args: serde_json::json!({ "path": "src/lib.rs" }),
        };
        let mut assistant = ChatMessage::assistant("");
        assistant.tool_calls.push(call);
        let mut tool_result = ChatMessage::assistant("fn main() {}");
        tool_result.role = crate::chat::ChatRole::Tool;
        tool_result.tool_call_id = Some("t1".into());
        let event = ChatAgentEvent::Transcript {
            messages: vec![ChatMessage::user("read it"), assistant, tool_result],
            failed_turn: None,
        };

        let wire = reencoded(&event);

        assert_eq!(wire, encoded(&event));
        assert_eq!(wire["event"], "transcript");
        assert_eq!(wire["messages"][1]["tool_calls"][0]["id"], "t1");
        assert_eq!(wire["messages"][2]["tool_call_id"], "t1");
        assert!(
            wire.get("failed_turn").is_none(),
            "a successful turn has nothing to retry"
        );
    }

    #[test]
    fn a_failed_transcript_carries_its_retry() {
        let event = ChatAgentEvent::Transcript {
            messages: vec![ChatMessage::user("earlier")],
            failed_turn: Some(ChatFailedTurn {
                prepared: vec![ChatMessage::user("write it")],
                turn_start: 1,
                checkpoint_len: 1,
                retry_allowed: true,
            }),
        };

        let wire = reencoded(&event);

        assert_eq!(wire, encoded(&event));
        assert_eq!(wire["failed_turn"]["turn_start"], 1);
        assert_eq!(wire["failed_turn"]["prepared"][0]["content"], "write it");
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
            skill: None,
            conversation_id: "conv".into(),
            root: ".".into(),
            history: Vec::new(),
            messages: Vec::new(),
            retry: None,
            previous_manifest: None,
            profile: None,
            model_profile: None,
            model: None,
            reasoning_effort: None,
            system_prompt: None,
            allow_destructive: false,
            interactive_input: false,
            unattended: None,
        };

        let json = serde_json::to_value(&params).unwrap();

        for absent in [
            "history",
            "messages",
            "retry",
            "previous_manifest",
            "profile",
            "model_profile",
            "reasoning_effort",
            "system_prompt",
            "unattended",
            "skill",
        ] {
            assert!(json.get(absent).is_none(), "{absent} must be omitted");
        }
        // The minimal form still decodes, so older senders stay valid.
        let decoded: ChatAgentStartParams =
            serde_json::from_value(serde_json::json!({ "conversation_id": "c", "root": "." }))
                .unwrap();
        assert!(decoded.history.is_empty() && decoded.retry.is_none());
        assert!(decoded.model_profile.is_none() && decoded.reasoning_effort.is_none());
        assert!(decoded.unattended.is_none());
        assert!(decoded.skill.is_none());
    }

    #[test]
    fn start_params_carry_the_skill_the_user_ran() {
        let decoded: ChatAgentStartParams = serde_json::from_value(serde_json::json!({
            "conversation_id": "c",
            "root": ".",
            "skill": "release",
        }))
        .unwrap();
        assert_eq!(decoded.skill.as_deref(), Some("release"));
        assert_eq!(serde_json::to_value(&decoded).unwrap()["skill"], "release");
    }

    #[test]
    fn start_params_carry_an_unattended_mode() {
        let decoded: ChatAgentStartParams = serde_json::from_value(serde_json::json!({
            "conversation_id": "c",
            "root": ".",
            "unattended": "automate",
        }))
        .unwrap();

        assert_eq!(decoded.unattended, Some(crate::UnattendedMode::Automate));
        assert_eq!(
            serde_json::to_value(&decoded).unwrap()["unattended"],
            "automate"
        );
    }

    #[test]
    fn start_params_carry_a_model_override_by_name() {
        let decoded: ChatAgentStartParams = serde_json::from_value(serde_json::json!({
            "conversation_id": "c",
            "root": ".",
            "profile": "build",
            "model_profile": "powerful",
            "reasoning_effort": "high",
        }))
        .unwrap();

        assert_eq!(decoded.profile.as_deref(), Some("build"));
        assert_eq!(decoded.model_profile.as_deref(), Some("powerful"));
        assert_eq!(decoded.reasoning_effort, Some(ReasoningEffort::High));
        let json = serde_json::to_value(&decoded).unwrap();
        assert_eq!(json["model_profile"], "powerful");
        assert_eq!(json["reasoning_effort"], "high");
        // A level outside the scale is a decode error, never a silent default.
        assert!(
            serde_json::from_value::<ChatAgentStartParams>(serde_json::json!({
                "conversation_id": "c",
                "root": ".",
                "reasoning_effort": "max",
            }))
            .is_err()
        );
    }

    #[test]
    fn progress_from_an_older_daemon_decodes_without_a_call() {
        let task_id = TaskId::new();
        let old = serde_json::json!({
            "event": "tool_progress",
            "task_id": task_id,
            "text": "thinking",
        });
        let decoded: ChatAgentEvent = serde_json::from_value(old.clone()).unwrap();
        assert!(matches!(
            &decoded,
            ChatAgentEvent::ToolProgress { call_id: None, .. }
        ));
        assert_eq!(serde_json::to_value(&decoded).unwrap(), old);
    }
}
