//! Explicit conversions between wire chat DTOs and the core conversation model.
//!
//! Transport types intentionally stop at this module. Core and provider
//! adapters use only `koteli-core` values, so serialized compatibility concerns
//! cannot leak into model execution.

use koteli_core::chat::{
    ChatEvent, ChatFailure, ChatResponse, ChatRetryStatus, ChatStreamDelta, ConfirmationAction,
    FailedTurn, LlmRequestContext,
};
use koteli_core::model::ProviderState;
use koteli_core::tool::{ChatMessage, ChatRole, ToolCall, ToolDef};
use koteli_protocol as wire;
use tokio::sync::oneshot;

/// Core-owned values decoded from one chat-completion request.
#[derive(Debug, Clone)]
pub struct CoreChatRequest {
    /// Optional application profile selected by the caller.
    pub profile_name: Option<String>,
    /// Ordered core conversation messages.
    pub messages: Vec<ChatMessage>,
    /// Optional client fallback prompt.
    pub system_prompt: Option<String>,
    /// Core tool definitions available for the request.
    pub tools: Vec<ToolDef>,
    /// Core request context and cache hints.
    pub request_context: LlmRequestContext,
}

/// Convert a wire chat request into core-owned values.
pub fn chat_request_to_core(request: wire::ChatCompletionParams) -> CoreChatRequest {
    CoreChatRequest {
        profile_name: request.profile_name,
        messages: request
            .messages
            .into_iter()
            .map(chat_message_to_core)
            .collect(),
        system_prompt: request.system_prompt,
        tools: request.tools.into_iter().map(tool_def_to_core).collect(),
        request_context: request_context_to_core(request.request_context),
    }
}

/// Build a wire chat request from core-owned values.
pub fn chat_request_from_core(
    profile_name: Option<String>,
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
    tools: &[ToolDef],
    request_context: &LlmRequestContext,
) -> wire::ChatCompletionParams {
    wire::ChatCompletionParams {
        profile_name,
        messages: messages
            .iter()
            .cloned()
            .map(chat_message_from_core)
            .collect(),
        system_prompt: system_prompt.map(str::to_owned),
        tools: tools.iter().cloned().map(tool_def_from_core).collect(),
        request_context: request_context_from_core(request_context.clone()),
    }
}

/// Convert a final core response to its wire representation.
pub fn chat_response_from_core(response: ChatResponse) -> wire::ChatCompletionResult {
    wire::ChatCompletionResult {
        content: response.content,
        reasoning: response.reasoning,
        reasoning_signature: response.reasoning_signature,
        provider_state: response.provider_state.map(provider_state_from_core),
        tool_calls: response
            .tool_calls
            .into_iter()
            .map(tool_call_from_core)
            .collect(),
        token_usage: response.token_usage,
        telemetry: response.telemetry,
    }
}

/// Convert a final wire response to its core representation.
pub fn chat_response_to_core(response: wire::ChatCompletionResult) -> ChatResponse {
    ChatResponse {
        content: response.content,
        reasoning: response.reasoning,
        reasoning_signature: response.reasoning_signature,
        provider_state: response.provider_state.map(provider_state_to_core),
        tool_calls: response
            .tool_calls
            .into_iter()
            .map(tool_call_to_core)
            .collect(),
        token_usage: response.token_usage,
        telemetry: response.telemetry,
    }
}

/// Convert a core failure to its wire representation.
pub fn chat_failure_from_core(failure: ChatFailure) -> wire::ChatFailure {
    wire::ChatFailure {
        error: failure.error,
        manifest: failure.manifest,
    }
}

/// Convert a wire failure to its core representation.
pub fn chat_failure_to_core(failure: wire::ChatFailure) -> ChatFailure {
    ChatFailure {
        error: failure.error,
        manifest: failure.manifest,
    }
}

/// Convert a core stream delta to its wire representation.
pub fn chat_stream_delta_from_core(delta: ChatStreamDelta) -> wire::ChatStreamDelta {
    wire::ChatStreamDelta {
        reasoning: delta.reasoning,
        content: delta.content,
        retry: delta.retry.map(chat_retry_from_core),
    }
}

/// Convert a wire stream delta to its core representation.
pub fn chat_stream_delta_to_core(delta: wire::ChatStreamDelta) -> ChatStreamDelta {
    ChatStreamDelta {
        reasoning: delta.reasoning,
        content: delta.content,
        retry: delta.retry.map(chat_retry_to_core),
    }
}

/// Convert one core agent event to its wire form, surrendering the
/// confirmation reply channel for the daemon to park.
///
/// WHY: `ChatEvent::ConfirmRequest` owns a `oneshot::Sender`, which cannot be
/// serialized. Returning it beside the wire event makes the split explicit:
/// the caller must keep the sender alive until a client answers by id.
/// Dropping it denies the call, which is the safe default.
pub fn chat_agent_event_from_core(
    event: ChatEvent,
) -> (
    wire::ChatAgentEvent,
    Option<oneshot::Sender<ConfirmationAction>>,
) {
    let wire_event = match event {
        ChatEvent::Retry(status) => wire::ChatAgentEvent::Retry(chat_retry_from_core(status)),
        ChatEvent::Token(text) => wire::ChatAgentEvent::Token { text },
        ChatEvent::ThoughtDelta(text) => wire::ChatAgentEvent::ThoughtDelta { text },
        ChatEvent::ThoughtCompleted { text, duration } => wire::ChatAgentEvent::ThoughtCompleted {
            text,
            // Saturate rather than wrap: a duration past u64 milliseconds is
            // already meaningless to a client, but a wrapped one reads as fast.
            duration_ms: u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        },
        ChatEvent::ToolCallMade { id, name, args } => {
            wire::ChatAgentEvent::ToolCallMade { id, name, args }
        }
        ChatEvent::ToolSuccess { id, output } => wire::ChatAgentEvent::ToolSuccess { id, output },
        ChatEvent::ToolOutput {
            id,
            text,
            total_lines,
        } => wire::ChatAgentEvent::ToolOutput {
            id,
            text,
            total_lines,
        },
        ChatEvent::ToolError { id, name, error } => {
            wire::ChatAgentEvent::ToolError { id, name, error }
        }
        ChatEvent::ToolProgress {
            task_id,
            text,
            call_id,
        } => wire::ChatAgentEvent::ToolProgress {
            task_id,
            text,
            call_id,
        },
        ChatEvent::ConfirmRequest {
            id,
            name,
            details,
            response,
        } => {
            return (
                wire::ChatAgentEvent::ConfirmRequest { id, name, details },
                Some(response),
            );
        }
        ChatEvent::TokenUsage(tokens) => wire::ChatAgentEvent::TokenUsage { tokens },
        ChatEvent::LlmCallCompleted(telemetry) => {
            wire::ChatAgentEvent::LlmCallCompleted(Box::new(telemetry))
        }
        ChatEvent::ContextWarning {
            estimated_tokens,
            percent,
        } => wire::ChatAgentEvent::ContextWarning {
            estimated_tokens,
            percent,
        },
        ChatEvent::Done => wire::ChatAgentEvent::Done,
        ChatEvent::PromptResolved {
            id,
            name,
            answer,
            by,
        } => wire::ChatAgentEvent::PromptResolved {
            id,
            name,
            answer: answer.map(confirmation_action_from_core),
            by_client: by,
        },
        ChatEvent::UserMessage { messages, by } => wire::ChatAgentEvent::UserMessage {
            messages: messages.into_iter().map(chat_message_from_core).collect(),
            by_client: by,
        },
        ChatEvent::MessageJoined { id, messages, by } => wire::ChatAgentEvent::MessageJoined {
            id,
            messages: messages.into_iter().map(chat_message_from_core).collect(),
            by_client: by,
        },
        ChatEvent::Error(failure) => wire::ChatAgentEvent::Error(chat_failure_from_core(failure)),
    };
    (wire_event, None)
}

/// What a client does with one wire agent event.
///
/// WHY: two wire events have no plain core counterpart. A confirmation needs a
/// reply channel the client owns, and the transcript is turn state rather than
/// something to render. Naming both keeps a client's bridge a single match.
pub enum ClientAgentStep {
    /// Render this event.
    Event(ChatEvent),
    /// Render `event`, then send whatever arrives on `answer` back to the
    /// daemon quoting `id`. A dropped sender means no answer: the daemon's
    /// expiry denies the call.
    Confirm {
        event: ChatEvent,
        id: String,
        answer: oneshot::Receiver<ConfirmationAction>,
    },
    /// The conversation after the turn, and how to retry it if it failed.
    Transcript {
        messages: Vec<ChatMessage>,
        failed_turn: Option<FailedTurn>,
    },
    /// The messages that started the turn, and the client that sent them.
    UserMessage {
        messages: Vec<ChatMessage>,
        by_client: String,
    },
}

/// Convert one wire agent event into what a client renders or keeps.
///
/// The inverse of [`chat_agent_event_from_core`]: a client renders a daemon
/// turn with the same code that rendered its own.
pub fn chat_agent_event_to_core(event: wire::ChatAgentEvent) -> ClientAgentStep {
    let event = match event {
        wire::ChatAgentEvent::Retry(status) => ChatEvent::Retry(chat_retry_to_core(status)),
        wire::ChatAgentEvent::Token { text } => ChatEvent::Token(text),
        wire::ChatAgentEvent::ThoughtDelta { text } => ChatEvent::ThoughtDelta(text),
        wire::ChatAgentEvent::ThoughtCompleted { text, duration_ms } => {
            ChatEvent::ThoughtCompleted {
                text,
                duration: std::time::Duration::from_millis(duration_ms),
            }
        }
        wire::ChatAgentEvent::ToolCallMade { id, name, args } => {
            ChatEvent::ToolCallMade { id, name, args }
        }
        wire::ChatAgentEvent::ToolSuccess { id, output } => ChatEvent::ToolSuccess { id, output },
        wire::ChatAgentEvent::ToolOutput {
            id,
            text,
            total_lines,
        } => ChatEvent::ToolOutput {
            id,
            text,
            total_lines,
        },
        wire::ChatAgentEvent::ToolError { id, name, error } => {
            ChatEvent::ToolError { id, name, error }
        }
        wire::ChatAgentEvent::ToolProgress {
            task_id,
            text,
            call_id,
        } => ChatEvent::ToolProgress {
            task_id,
            text,
            call_id,
        },
        wire::ChatAgentEvent::ConfirmRequest { id, name, details } => {
            let (response, answer) = oneshot::channel();
            return ClientAgentStep::Confirm {
                event: ChatEvent::ConfirmRequest {
                    id: id.clone(),
                    name,
                    details,
                    response,
                },
                id,
                answer,
            };
        }
        // A client that asks for typed prompts and bridges to core events
        // renders one as the confirmation it always rendered.
        wire::ChatAgentEvent::Prompt {
            id, kind, details, ..
        } => {
            let name = match kind {
                wire::PromptKind::ToolPermission { tool } => tool,
                wire::PromptKind::MergeGate { .. } => "merge_unverified".to_owned(),
                wire::PromptKind::WorkerQuestion { .. } => {
                    koteli_core::human_question::ASK_HUMAN_TOOL.to_owned()
                }
            };
            let (response, answer) = oneshot::channel();
            return ClientAgentStep::Confirm {
                event: ChatEvent::ConfirmRequest {
                    id: id.clone(),
                    name,
                    details,
                    response,
                },
                id,
                answer,
            };
        }
        wire::ChatAgentEvent::TokenUsage { tokens } => ChatEvent::TokenUsage(tokens),
        wire::ChatAgentEvent::LlmCallCompleted(telemetry) => {
            ChatEvent::LlmCallCompleted(*telemetry)
        }
        wire::ChatAgentEvent::ContextWarning {
            estimated_tokens,
            percent,
        } => ChatEvent::ContextWarning {
            estimated_tokens,
            percent,
        },
        wire::ChatAgentEvent::UserMessage {
            messages,
            by_client,
        } => {
            return ClientAgentStep::UserMessage {
                messages: messages.into_iter().map(chat_message_to_core).collect(),
                by_client,
            };
        }
        wire::ChatAgentEvent::MessageJoined {
            id,
            messages,
            by_client,
        } => ChatEvent::MessageJoined {
            id,
            messages: messages.into_iter().map(chat_message_to_core).collect(),
            by: by_client,
        },
        wire::ChatAgentEvent::PromptResolved {
            id,
            name,
            answer,
            by_client,
        } => ChatEvent::PromptResolved {
            id,
            name,
            answer: answer.map(confirmation_action_to_core),
            by: by_client,
        },
        wire::ChatAgentEvent::Transcript {
            messages,
            failed_turn,
        } => {
            return ClientAgentStep::Transcript {
                messages: messages.into_iter().map(chat_message_to_core).collect(),
                failed_turn: failed_turn.map(failed_turn_to_core),
            };
        }
        wire::ChatAgentEvent::Done => ChatEvent::Done,
        wire::ChatAgentEvent::Error(failure) => ChatEvent::Error(chat_failure_to_core(failure)),
    };
    ClientAgentStep::Event(event)
}

/// Convert a failed turn to its wire form.
pub fn failed_turn_from_core(failed: FailedTurn) -> wire::ChatFailedTurn {
    wire::ChatFailedTurn {
        prepared: failed
            .prepared
            .into_iter()
            .map(chat_message_from_core)
            .collect(),
        turn_start: u64::try_from(failed.turn_start).unwrap_or(u64::MAX),
        checkpoint_len: u64::try_from(failed.checkpoint_len).unwrap_or(u64::MAX),
        retry_allowed: failed.retry_allowed,
    }
}

/// Convert a wire failed turn back to the core form.
///
/// Offsets saturate rather than wrap; the daemon still checks them against the
/// history before retrying, since they arrive from a client.
pub fn failed_turn_to_core(failed: wire::ChatFailedTurn) -> FailedTurn {
    FailedTurn {
        prepared: failed
            .prepared
            .into_iter()
            .map(chat_message_to_core)
            .collect(),
        turn_start: usize::try_from(failed.turn_start).unwrap_or(usize::MAX),
        checkpoint_len: usize::try_from(failed.checkpoint_len).unwrap_or(usize::MAX),
        retry_allowed: failed.retry_allowed,
    }
}

/// Convert a core confirmation answer to its wire form.
pub fn confirmation_action_from_core(action: ConfirmationAction) -> wire::ChatConfirmationAction {
    match action {
        ConfirmationAction::AllowOnce => wire::ChatConfirmationAction::AllowOnce,
        ConfirmationAction::AllowSession => wire::ChatConfirmationAction::AllowSession,
        ConfirmationAction::AllowDir => wire::ChatConfirmationAction::AllowDir,
        ConfirmationAction::AskAgent(message) => wire::ChatConfirmationAction::AskAgent { message },
        ConfirmationAction::Deny => wire::ChatConfirmationAction::Deny,
    }
}

/// Convert a client's confirmation answer to the core action.
pub fn confirmation_action_to_core(action: wire::ChatConfirmationAction) -> ConfirmationAction {
    match action {
        wire::ChatConfirmationAction::AllowOnce => ConfirmationAction::AllowOnce,
        wire::ChatConfirmationAction::AllowSession => ConfirmationAction::AllowSession,
        wire::ChatConfirmationAction::AllowDir => ConfirmationAction::AllowDir,
        wire::ChatConfirmationAction::AskAgent { message } => ConfirmationAction::AskAgent(message),
        wire::ChatConfirmationAction::Deny => ConfirmationAction::Deny,
    }
}

/// Convert one wire message to its core representation.
pub fn chat_message_to_core(message: wire::ChatMessage) -> ChatMessage {
    ChatMessage {
        role: match message.role {
            wire::ChatRole::User => ChatRole::User,
            wire::ChatRole::Assistant => ChatRole::Assistant,
            wire::ChatRole::Tool => ChatRole::Tool,
        },
        content: message.content,
        reasoning: message.reasoning,
        reasoning_signature: message.reasoning_signature,
        provider_state: message.provider_state.map(provider_state_to_core),
        tool_call_id: message.tool_call_id,
        tool_calls: message
            .tool_calls
            .into_iter()
            .map(tool_call_to_core)
            .collect(),
        trust: message.trust,
        source: message.source,
        // WHY: the wire carries text history only; images never cross it.
        images: Vec::new(),
        scope: message.scope,
    }
}

/// Convert one core message to its wire representation.
pub fn chat_message_from_core(message: ChatMessage) -> wire::ChatMessage {
    wire::ChatMessage {
        role: match message.role {
            ChatRole::User => wire::ChatRole::User,
            ChatRole::Assistant => wire::ChatRole::Assistant,
            ChatRole::Tool => wire::ChatRole::Tool,
        },
        content: message.content,
        reasoning: message.reasoning,
        reasoning_signature: message.reasoning_signature,
        provider_state: message.provider_state.map(provider_state_from_core),
        tool_call_id: message.tool_call_id,
        tool_calls: message
            .tool_calls
            .into_iter()
            .map(tool_call_from_core)
            .collect(),
        trust: message.trust,
        source: message.source,
        scope: message.scope,
    }
}

fn tool_def_to_core(tool: wire::ToolDef) -> ToolDef {
    ToolDef {
        name: tool.name,
        description: tool.description,
        input_schema: tool.input_schema,
        is_destructive: tool.is_destructive,
    }
}

fn tool_def_from_core(tool: ToolDef) -> wire::ToolDef {
    wire::ToolDef {
        name: tool.name,
        description: tool.description,
        input_schema: tool.input_schema,
        is_destructive: tool.is_destructive,
    }
}

fn tool_call_to_core(call: wire::ToolCall) -> ToolCall {
    ToolCall {
        id: call.id,
        name: call.name,
        args: call.args,
    }
}

fn tool_call_from_core(call: ToolCall) -> wire::ToolCall {
    wire::ToolCall {
        id: call.id,
        name: call.name,
        args: call.args,
    }
}

fn provider_state_to_core(state: wire::ProviderState) -> ProviderState {
    ProviderState {
        provider: state.provider,
        data: state.data,
    }
}

fn provider_state_from_core(state: ProviderState) -> wire::ProviderState {
    wire::ProviderState {
        provider: state.provider,
        data: state.data,
    }
}

fn request_context_to_core(context: wire::LlmRequestContext) -> LlmRequestContext {
    LlmRequestContext {
        purpose: context.purpose,
        conversation_id: context.conversation_id,
        context_window: context.context_window,
        previous_manifest: context.previous_manifest,
        max_output_tokens: context.max_output_tokens,
        automatic_continuation: context.automatic_continuation,
        // WHY none: a plain completion has no thinking level on the wire; only
        // a daemon agent turn picks one, through its `ChatConfig` (I-043).
        reasoning_effort: None,
        // WHY false: nothing on the wire asks for text only; a turn's last
        // allowed call does, inside the daemon (I-100 S1).
        text_only: false,
    }
}

fn request_context_from_core(context: LlmRequestContext) -> wire::LlmRequestContext {
    wire::LlmRequestContext {
        purpose: context.purpose,
        conversation_id: context.conversation_id,
        context_window: context.context_window,
        previous_manifest: context.previous_manifest,
        max_output_tokens: context.max_output_tokens,
        automatic_continuation: context.automatic_continuation,
    }
}

fn chat_retry_to_core(status: wire::ChatRetryStatus) -> ChatRetryStatus {
    ChatRetryStatus {
        attempt: status.attempt,
        max_attempts: status.max_attempts,
        delay_ms: status.delay_ms,
        kind: status.kind,
        message: status.message,
        reset_partial: status.reset_partial,
    }
}

fn chat_retry_from_core(status: ChatRetryStatus) -> wire::ChatRetryStatus {
    wire::ChatRetryStatus {
        attempt: status.attempt,
        max_attempts: status.max_attempts,
        delay_ms: status.delay_ms,
        kind: status.kind,
        message: status.message,
        reset_partial: status.reset_partial,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_shared::context::ContextTrust;
    use koteli_shared::id::TaskId;

    /// A wire event after a trip through the client-side conversion and back.
    fn through_client(event: wire::ChatAgentEvent) -> serde_json::Value {
        let ClientAgentStep::Event(core) = chat_agent_event_to_core(event) else {
            panic!("a renderable event must convert to a core event");
        };
        serde_json::to_value(chat_agent_event_from_core(core).0).unwrap()
    }

    #[test]
    fn renderable_agent_events_survive_the_client_conversion() {
        let events = [
            wire::ChatAgentEvent::Token { text: "hi".into() },
            wire::ChatAgentEvent::ThoughtDelta { text: "hm".into() },
            wire::ChatAgentEvent::ThoughtCompleted {
                text: "done".into(),
                duration_ms: 1_250,
            },
            wire::ChatAgentEvent::ToolCallMade {
                id: "t1".into(),
                name: "read_file".into(),
                args: serde_json::json!({ "path": "a.rs" }),
            },
            wire::ChatAgentEvent::ToolSuccess {
                id: "t1".into(),
                output: "ok".into(),
            },
            wire::ChatAgentEvent::ToolOutput {
                id: "t1".into(),
                text: "compiling\n".into(),
                total_lines: 1,
            },
            wire::ChatAgentEvent::ToolError {
                id: "t1".into(),
                name: "read_file".into(),
                error: "missing".into(),
            },
            wire::ChatAgentEvent::ToolProgress {
                task_id: TaskId::new(),
                text: "worker thinking".into(),
                call_id: Some("t1".into()),
            },
            wire::ChatAgentEvent::TokenUsage { tokens: 7 },
            wire::ChatAgentEvent::ContextWarning {
                estimated_tokens: 900,
                percent: 90,
            },
            wire::ChatAgentEvent::Done,
        ];
        for event in events {
            let expected = serde_json::to_value(&event).unwrap();
            assert_eq!(through_client(event), expected);
        }
    }

    #[tokio::test]
    async fn a_client_confirmation_answer_reaches_the_step_receiver() {
        let step = chat_agent_event_to_core(wire::ChatAgentEvent::ConfirmRequest {
            id: "c1".into(),
            name: "write_file".into(),
            details: "notes.txt".into(),
        });
        let ClientAgentStep::Confirm {
            event: ChatEvent::ConfirmRequest { id, response, .. },
            id: step_id,
            answer,
        } = step
        else {
            panic!("a confirm request must become a confirmation step");
        };

        response.send(ConfirmationAction::AllowSession).unwrap();

        assert_eq!((id.as_str(), step_id.as_str()), ("c1", "c1"));
        assert!(matches!(
            answer.await.unwrap(),
            ConfirmationAction::AllowSession
        ));
    }

    #[test]
    fn a_transcript_step_carries_messages_and_the_failed_turn() {
        let failed = FailedTurn {
            prepared: vec![ChatMessage::user("write it")],
            turn_start: 1,
            checkpoint_len: 1,
            retry_allowed: false,
        };
        let step = chat_agent_event_to_core(wire::ChatAgentEvent::Transcript {
            messages: vec![chat_message_from_core(ChatMessage::user("earlier"))],
            failed_turn: Some(failed_turn_from_core(failed.clone())),
        });

        let ClientAgentStep::Transcript {
            messages,
            failed_turn: Some(restored),
        } = step
        else {
            panic!("a failed transcript must keep its retry");
        };

        assert_eq!(messages, [ChatMessage::user("earlier")]);
        assert_eq!(restored.prepared, failed.prepared);
        assert_eq!(
            (restored.turn_start, restored.checkpoint_len),
            (failed.turn_start, failed.checkpoint_len)
        );
        assert!(!restored.retry_allowed);
    }

    #[test]
    fn every_confirmation_action_round_trips() {
        for action in [
            ConfirmationAction::AllowOnce,
            ConfirmationAction::AllowSession,
            ConfirmationAction::AllowDir,
            ConfirmationAction::AskAgent("use a temp file".into()),
            ConfirmationAction::Deny,
        ] {
            let wire = confirmation_action_from_core(action);
            let back = confirmation_action_from_core(confirmation_action_to_core(wire.clone()));
            assert_eq!(back, wire);
        }
    }

    #[test]
    fn chat_request_round_trip_preserves_trust_tools_and_context() {
        let core = CoreChatRequest {
            profile_name: Some("build".into()),
            messages: vec![ChatMessage::untrusted_user(
                "repository text",
                "repository_file:README.md",
            )],
            system_prompt: Some("fallback".into()),
            tools: vec![ToolDef {
                name: "read_file".into(),
                description: "Read a file".into(),
                input_schema: serde_json::json!({"type": "object"}),
                is_destructive: false,
            }],
            request_context: LlmRequestContext {
                purpose: "chat".into(),
                conversation_id: Some("conversation-1".into()),
                context_window: Some(32_000),
                previous_manifest: None,
                max_output_tokens: Some(2_000),
                automatic_continuation: false,
                reasoning_effort: None,
                text_only: false,
            },
        };

        let wire = chat_request_from_core(
            core.profile_name.clone(),
            &core.messages,
            core.system_prompt.as_deref(),
            &core.tools,
            &core.request_context,
        );
        let decoded = chat_request_to_core(wire);

        assert_eq!(decoded.profile_name, core.profile_name);
        assert_eq!(decoded.messages, core.messages);
        assert_eq!(decoded.messages[0].trust, ContextTrust::UntrustedData);
        assert_eq!(decoded.tools, core.tools);
        assert_eq!(decoded.request_context, core.request_context);
    }

    #[test]
    fn response_failure_and_stream_conversions_are_lossless() {
        let failure = ChatFailure::invalid("bad response");
        let decoded_failure = chat_failure_to_core(chat_failure_from_core(failure.clone()));
        assert_eq!(decoded_failure.to_string(), failure.to_string());
        assert_eq!(decoded_failure.manifest, failure.manifest);

        let delta = ChatStreamDelta::retry(ChatRetryStatus {
            attempt: 2,
            max_attempts: 6,
            delay_ms: 250,
            kind: koteli_shared::error::ProviderErrorKind::Network,
            message: "retry".into(),
            reset_partial: true,
        });
        assert_eq!(
            chat_stream_delta_to_core(chat_stream_delta_from_core(delta.clone())),
            delta
        );

        let response = ChatResponse {
            content: "done".into(),
            reasoning: "checked".into(),
            reasoning_signature: Some("signature".into()),
            provider_state: Some(ProviderState {
                provider: "test".into(),
                data: serde_json::json!({"cursor": 1}),
            }),
            tool_calls: vec![ToolCall {
                id: "call-1".into(),
                name: "read_file".into(),
                args: serde_json::json!({"path": "README.md"}),
            }],
            token_usage: 7,
            telemetry: None,
        };
        assert_eq!(
            chat_response_to_core(chat_response_from_core(response.clone())),
            response
        );
    }
}
