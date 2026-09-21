//! Explicit conversions between wire chat DTOs and the core conversation model.
//!
//! Transport types intentionally stop at this module. Core and provider
//! adapters use only `koteli-core` values, so serialized compatibility concerns
//! cannot leak into model execution.

use koteli_core::chat::{
    ChatEvent, ChatFailure, ChatResponse, ChatRetryStatus, ChatStreamDelta, ConfirmationAction,
    LlmRequestContext,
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
        ChatEvent::ToolError { id, name, error } => {
            wire::ChatAgentEvent::ToolError { id, name, error }
        }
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
        ChatEvent::Error(failure) => wire::ChatAgentEvent::Error(chat_failure_from_core(failure)),
    };
    (wire_event, None)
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
    }
}

fn chat_message_from_core(message: ChatMessage) -> wire::ChatMessage {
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
