use std::sync::Arc;

use async_trait::async_trait;
use koteli_shared::context::{
    ContextTrust, UNTRUSTED_CONTEXT_RULE, estimate_tokens, serialize_untrusted_data,
    untrusted_source_label,
};
use koteli_shared::error::LLMError;

use crate::chat::{
    ChatBackend, ChatFailure, ChatResponse, ChatRetryStatus, ChatStreamDelta, Conversation,
};
use crate::tool::{ChatMessage, ChatRole, Tool, ToolCall, ToolDef, ToolResult};

#[derive(Debug, Clone)]
pub struct ToolLoopConfig {
    pub max_turns: u32,
    pub max_continuations: u32,
    pub max_total_tokens: Option<u64>,
    pub max_turn_message: String,
    /// Context-window fill percentage at which the loop reports pressure, so
    /// clients can compact before [`CONTEXT_OVERFLOW_PERCENT`] fails the turn.
    pub context_warning_percent: u8,
    /// Where the loop records its spend; its reserve counts against
    /// `max_total_tokens`.
    pub meter: Option<Arc<TokenMeter>>,
}

/// Default for [`ToolLoopConfig::context_warning_percent`].
pub const DEFAULT_CONTEXT_WARNING_PERCENT: u8 = 80;

/// Fill percentage at which a request is refused as a context overflow.
pub const CONTEXT_OVERFLOW_PERCENT: u8 = 95;

impl ToolLoopConfig {
    pub fn new(max_turns: u32) -> Self {
        Self {
            max_turns,
            max_continuations: 0,
            max_total_tokens: None,
            max_turn_message: "Reached maximum turn limit.".into(),
            context_warning_percent: DEFAULT_CONTEXT_WARNING_PERCENT,
            meter: None,
        }
    }

    /// Warn at `percent` of the context window instead of the default.
    ///
    /// INVARIANT: capped below [`CONTEXT_OVERFLOW_PERCENT`]. The overflow check
    /// runs first, so a warning at or above it could never fire; the daemon
    /// accepts thresholds up to 95.
    pub fn with_context_warning_percent(mut self, percent: u8) -> Self {
        self.context_warning_percent = percent.min(CONTEXT_OVERFLOW_PERCENT - 1);
        self
    }

    pub fn with_max_continuations(mut self, max_continuations: u32) -> Self {
        self.max_continuations = max_continuations;
        self
    }

    pub fn with_max_total_tokens(mut self, max_total_tokens: u64) -> Self {
        self.max_total_tokens = Some(max_total_tokens);
        self
    }

    /// Record the loop's spend in `meter`, and stop once that spend and
    /// the tokens `meter` reserved for children pass `max_total_tokens`.
    pub fn with_meter(mut self, meter: Arc<TokenMeter>) -> Self {
        self.meter = Some(meter);
        self
    }
}

/// What one agent attempt's model calls spent and what it reserved for its
/// children, shared by its tool loop and its `spawn_subtask` tool.
///
/// WHY one meter for both: a parent and its children draw on one task
/// budget (AO3b), so a child's share must come out of what the parent has
/// not spent, and the parent may not spend what it handed on.
#[derive(Debug, Default)]
pub struct TokenMeter {
    state: std::sync::Mutex<MeterState>,
}

#[derive(Debug, Default, Clone, Copy)]
struct MeterState {
    spent: u64,
    reserved: u64,
}

impl TokenMeter {
    /// Tokens the agent's own model calls spent.
    pub fn spent(&self) -> u64 {
        self.lock().spent
    }

    /// Tokens reserved for children.
    pub fn reserved(&self) -> u64 {
        self.lock().reserved
    }

    /// Tokens the attempt used: its own spend and what its children still
    /// hold.
    ///
    /// WHY the reserve counts: a child gives back what it left when it
    /// ends, so a reserve is what the children used or may still use.
    pub fn used(&self) -> u64 {
        let state = self.lock();
        state.spent.saturating_add(state.reserved)
    }

    /// Reserves what `share` picks from the tokens of `total` the spend and
    /// earlier reserves left, or returns those left tokens when it picks
    /// nothing.
    pub fn reserve(&self, total: u64, share: impl FnOnce(u64) -> Option<u64>) -> Result<u64, u64> {
        let mut state = self.lock();
        let left = total.saturating_sub(state.spent.saturating_add(state.reserved));
        let tokens = share(left).filter(|tokens| *tokens <= left).ok_or(left)?;
        state.reserved += tokens;
        Ok(tokens)
    }

    /// Returns `tokens` a child never got.
    pub fn release(&self, tokens: u64) {
        let mut state = self.lock();
        state.reserved = state.reserved.saturating_sub(tokens);
    }

    /// Sets what the agent's own model calls spent so far; its tool loop
    /// calls this after every response.
    pub fn record_spent(&self, spent: u64) {
        self.lock().spent = spent;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MeterState> {
        // WHY recover: the meter holds two numbers, and a panicked tool
        // must not stop the loop from counting.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Debug, Clone)]
pub struct ToolLoopOutcome {
    pub final_content: String,
    pub token_usage: u64,
    pub turns: u32,
    pub hit_turn_limit: bool,
}

#[derive(Debug, Clone)]
pub enum ToolDecision {
    Execute,
    Skip(ToolResult),
    AddUserMessage { message: String, result: ToolResult },
}

#[async_trait]
pub trait ToolLoopObserver: Send {
    async fn before_model_turn(&mut self, _turn: u32) -> Result<(), ChatFailure> {
        Ok(())
    }

    async fn on_model_response(&mut self, _response: &ChatResponse) {}

    async fn on_token(&mut self, _token: &str) {}

    async fn on_reasoning(&mut self, _delta: &str) {}

    async fn on_retry(&mut self, _status: &ChatRetryStatus) {}

    async fn on_token_usage(&mut self, _total: u64) {}

    async fn on_context_pressure(&mut self, _estimated_tokens: u64, _percent: u8) {}

    async fn on_tool_call(&mut self, _call: &ToolCall) {}

    async fn before_tool_call(&mut self, _call: &ToolCall, _def: &ToolDef) -> ToolDecision {
        ToolDecision::Execute
    }

    async fn on_tool_result(&mut self, _call: &ToolCall, _result: &ToolResult) {}

    async fn on_turn_limit_continue(
        &mut self,
        _completed_turns: u32,
        _max_turns: u32,
        _continuation: u32,
        _max_continuations: u32,
    ) {
    }

    async fn on_max_turns(&mut self, _message: &str) {}

    /// Messages to add as user messages before the next model turn, such as
    /// ones a human sent a running worker.
    async fn take_user_messages(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// Called when the model answers without tool calls. Returned messages
    /// are added as user messages and the loop goes on; none ends it.
    async fn continue_after_answer(
        &mut self,
        _response: &ChatResponse,
    ) -> Result<Vec<String>, ChatFailure> {
        Ok(Vec::new())
    }
}

pub struct NoopToolLoopObserver;

#[async_trait]
impl ToolLoopObserver for NoopToolLoopObserver {}

pub async fn run_tool_loop(
    backend: &dyn ChatBackend,
    tools: &[Arc<dyn Tool>],
    conversation: &mut Conversation,
    config: ToolLoopConfig,
    observer: &mut dyn ToolLoopObserver,
) -> Result<ToolLoopOutcome, ChatFailure> {
    let tool_defs: Vec<ToolDef> = tools.iter().map(|t| t.def()).collect();
    let mut accumulated_tokens = 0u64;
    let total_turn_limit = config
        .max_turns
        .saturating_mul(config.max_continuations.saturating_add(1));

    for turn in 0..total_turn_limit {
        normalize_tool_call_messages(&mut conversation.messages);
        // Distinguish the user-initiated first call from automatic agent-loop
        // continuations so daemon-backed backends can reject a continuation
        // when the conversation has been interrupted by any client.
        conversation.request_context.automatic_continuation = turn > 0;
        observer.before_model_turn(turn).await?;
        for message in observer.take_user_messages().await {
            conversation.messages.push(ChatMessage::user(message));
        }

        if let Some(window) = conversation
            .request_context
            .context_window
            .filter(|window| *window > 0)
        {
            let estimated = estimate_conversation_tokens(conversation, &tool_defs);
            let percent = estimated
                .saturating_mul(100)
                .saturating_div(window)
                .min(100) as u8;
            if percent >= CONTEXT_OVERFLOW_PERCENT {
                return Err(LLMError::ContextOverflow {
                    tokens: estimated,
                    limit: window,
                }
                .into());
            }
            if percent >= config.context_warning_percent {
                observer.on_context_pressure(estimated, percent).await;
            }
        }

        let (response, streamed_content) = {
            let (stream_tx, mut stream_rx) =
                tokio::sync::mpsc::channel(crate::chat::CHAT_STREAM_CHANNEL_CAPACITY);
            let mut streamed_content = String::new();
            let request = backend.chat_with_context_stream(
                &conversation.messages,
                conversation.system_prompt.as_deref(),
                &tool_defs,
                &conversation.request_context,
                stream_tx,
            );
            tokio::pin!(request);
            loop {
                tokio::select! {
                    result = &mut request => {
                        let response = result?;
                        while let Ok(delta) = stream_rx.try_recv() {
                            forward_stream_delta(delta, observer, &mut streamed_content).await;
                        }
                        break (response, streamed_content);
                    }
                    Some(delta) = stream_rx.recv() => {
                        forward_stream_delta(delta, observer, &mut streamed_content).await;
                    }
                }
            }
        };

        if let Some(telemetry) = &response.telemetry {
            conversation.request_context.previous_manifest = Some(telemetry.manifest.clone());
        }

        accumulated_tokens = accumulated_tokens.saturating_add(response.token_usage);
        let reserved = config.meter.as_ref().map_or(0, |meter| {
            meter.record_spent(accumulated_tokens);
            meter.reserved()
        });
        let committed = accumulated_tokens.saturating_add(reserved);
        if let Some(limit) = config.max_total_tokens
            && committed > limit
        {
            return Err(LLMError::TokenLimit {
                requested: committed,
                max: limit,
            }
            .into());
        }
        if !streamed_content.is_empty() {
            if let Some(remaining) = response.content.strip_prefix(&streamed_content) {
                if !remaining.is_empty() {
                    observer.on_token(remaining).await;
                }
            } else {
                tracing::warn!(
                    streamed_bytes = streamed_content.len(),
                    final_bytes = response.content.len(),
                    "streamed content did not match the final provider response"
                );
            }
        }
        observer.on_model_response(&response).await;
        observer.on_token_usage(accumulated_tokens).await;

        if streamed_content.is_empty() {
            for token in response.content.split_inclusive(' ') {
                observer.on_token(token).await;
            }
        }

        if response.tool_calls.is_empty() {
            let mut message = ChatMessage::assistant(&response.content);
            message.reasoning = response.reasoning.clone();
            message.reasoning_signature = response.reasoning_signature.clone();
            message.provider_state = response.provider_state.clone();
            conversation.messages.push(message);
            let follow_up = observer.continue_after_answer(&response).await?;
            if !follow_up.is_empty() {
                for message in follow_up {
                    conversation.messages.push(ChatMessage::user(message));
                }
                continue;
            }
            return Ok(ToolLoopOutcome {
                final_content: response.content,
                token_usage: accumulated_tokens,
                turns: turn + 1,
                hit_turn_limit: false,
            });
        }

        let mut message =
            ChatMessage::assistant_with_tool_calls(&response.content, response.tool_calls.clone());
        message.reasoning = response.reasoning.clone();
        message.reasoning_signature = response.reasoning_signature.clone();
        message.provider_state = response.provider_state.clone();
        conversation.messages.push(message);

        let mut deferred_user_messages = Vec::new();
        for call in &response.tool_calls {
            observer.on_tool_call(call).await;
            let execution = execute_tool_call(tools, call, observer).await;
            observer.on_tool_result(call, &execution.result).await;
            conversation.messages.push(ChatMessage::tool(
                &call.id,
                tool_result_message(&execution.result),
            ));
            if let Some(message) = execution.deferred_user_message {
                deferred_user_messages.push(message);
            }
        }

        for message in deferred_user_messages {
            conversation.messages.push(ChatMessage::user(message));
        }

        let completed_turns = turn + 1;
        if config.max_turns > 0
            && completed_turns < total_turn_limit
            && completed_turns % config.max_turns == 0
        {
            let continuation = completed_turns / config.max_turns;
            observer
                .on_turn_limit_continue(
                    completed_turns,
                    config.max_turns,
                    continuation,
                    config.max_continuations,
                )
                .await;
        }
    }

    let message = config.max_turn_message;
    conversation.messages.push(ChatMessage::assistant(&message));
    observer.on_max_turns(&message).await;
    Ok(ToolLoopOutcome {
        final_content: message,
        token_usage: accumulated_tokens,
        turns: total_turn_limit,
        hit_turn_limit: true,
    })
}

async fn forward_stream_delta(
    delta: ChatStreamDelta,
    observer: &mut dyn ToolLoopObserver,
    streamed_content: &mut String,
) {
    if let Some(status) = delta.retry {
        if status.reset_partial {
            streamed_content.clear();
        }
        observer.on_retry(&status).await;
    }
    if !delta.reasoning.is_empty() {
        observer.on_reasoning(&delta.reasoning).await;
    }
    if !delta.content.is_empty() {
        streamed_content.push_str(&delta.content);
        observer.on_token(&delta.content).await;
    }
}

fn estimate_conversation_tokens(conversation: &Conversation, tools: &[ToolDef]) -> u64 {
    let bytes = conversation
        .system_prompt
        .as_ref()
        .map(|prompt| prompt.len() + 2 + UNTRUSTED_CONTEXT_RULE.len())
        .unwrap_or(UNTRUSTED_CONTEXT_RULE.len())
        .saturating_add(
            conversation
                .messages
                .iter()
                .map(|message| {
                    let untrusted = message.trust == ContextTrust::UntrustedData
                        || (message.trust == ContextTrust::Legacy
                            && message.role == ChatRole::Tool);
                    let content_bytes = if untrusted {
                        serialize_untrusted_data(
                            untrusted_source_label(message.source.as_deref()),
                            &message.content,
                        )
                        .len()
                    } else {
                        message.content.len()
                    };
                    content_bytes
                        + message.reasoning.len()
                        + message.reasoning_signature.as_ref().map_or(0, String::len)
                        + serde_json::to_vec(&message.tool_calls)
                            .map(|value| value.len())
                            .unwrap_or_default()
                })
                .sum::<usize>(),
        )
        .saturating_add(
            tools
                .iter()
                .map(|tool| {
                    serde_json::to_vec(tool)
                        .map(|value| value.len())
                        .unwrap_or_default()
                })
                .sum::<usize>(),
        );
    estimate_tokens(bytes)
}

#[derive(Debug, Clone)]
struct ToolExecution {
    result: ToolResult,
    deferred_user_message: Option<String>,
}

async fn execute_tool_call(
    tools: &[Arc<dyn Tool>],
    call: &ToolCall,
    observer: &mut dyn ToolLoopObserver,
) -> ToolExecution {
    let Some(tool) = tools.iter().find(|tool| tool.def().name == call.name) else {
        return ToolExecution {
            result: ToolResult::Error(format!("unknown tool: {}", call.name)),
            deferred_user_message: None,
        };
    };

    let mut def = tool.def();
    def.is_destructive = tool.requires_confirmation(&call.args);
    match observer.before_tool_call(call, &def).await {
        ToolDecision::Execute => ToolExecution {
            result: tool.call(call.args.clone()).await,
            deferred_user_message: None,
        },
        ToolDecision::Skip(result) => ToolExecution {
            result,
            deferred_user_message: None,
        },
        ToolDecision::AddUserMessage { message, result } => ToolExecution {
            result,
            deferred_user_message: Some(message),
        },
    }
}

pub(crate) fn normalize_tool_call_messages(messages: &mut Vec<ChatMessage>) {
    let mut normalized = Vec::with_capacity(messages.len());
    let mut i = 0;

    while i < messages.len() {
        let message = messages[i].clone();
        if message.role != ChatRole::Assistant || message.tool_calls.is_empty() {
            normalized.push(message);
            i += 1;
            continue;
        }

        let required_ids: Vec<&str> = message
            .tool_calls
            .iter()
            .map(|call| call.id.as_str())
            .collect();
        let mut matched_positions: Vec<usize> = Vec::with_capacity(required_ids.len());
        let mut scan = i + 1;

        while scan < messages.len() && matched_positions.len() < required_ids.len() {
            let candidate = &messages[scan];
            if candidate.role == ChatRole::Assistant && !candidate.tool_calls.is_empty() {
                break;
            }

            if candidate.role == ChatRole::Tool
                && let Some(tool_call_id) = candidate.tool_call_id.as_deref()
                && required_ids.contains(&tool_call_id)
                && !matched_positions
                    .iter()
                    .any(|pos| messages[*pos].tool_call_id.as_deref() == Some(tool_call_id))
            {
                matched_positions.push(scan);
            }

            scan += 1;
        }

        if matched_positions.len() != required_ids.len() {
            normalized.push(message);
            i += 1;
            continue;
        }

        normalized.push(message);
        for pos in &matched_positions {
            normalized.push(messages[*pos].clone());
        }

        let last_matched_position = *matched_positions
            .iter()
            .max()
            .expect("matched positions are non-empty");
        for (pos, message) in messages
            .iter()
            .enumerate()
            .take(last_matched_position + 1)
            .skip(i + 1)
        {
            if !matched_positions.contains(&pos) {
                normalized.push(message.clone());
            }
        }

        i = last_matched_position + 1;
    }

    *messages = normalized;
}

pub fn tool_result_message(result: &ToolResult) -> String {
    match result {
        ToolResult::Text(text) => text.clone(),
        ToolResult::Error(error) => format!("error: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use serde_json::json;

    fn tool_call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "search".into(),
            args: json!({}),
        }
    }

    fn response(content: &str, tool_calls: Vec<ToolCall>) -> ChatResponse {
        ChatResponse {
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls,
            token_usage: 1,
            telemetry: None,
        }
    }

    struct ScriptedBackend {
        responses: Mutex<VecDeque<ChatResponse>>,
        /// The user messages each request carried, in order.
        user_messages: Mutex<Vec<Vec<String>>>,
    }

    impl ScriptedBackend {
        fn new(responses: Vec<ChatResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                user_messages: Mutex::new(Vec::new()),
            }
        }

        fn remaining(&self) -> usize {
            self.responses.lock().unwrap().len()
        }
    }

    #[async_trait]
    impl ChatBackend for ScriptedBackend {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            self.user_messages.lock().unwrap().push(
                messages
                    .iter()
                    .filter(|message| message.role == ChatRole::User)
                    .map(|message| message.content.clone())
                    .collect(),
            );
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| ChatFailure::invalid("no scripted response"))
        }
    }

    struct SearchTool;

    #[async_trait]
    impl Tool for SearchTool {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: "search".into(),
                description: "searches".into(),
                input_schema: json!({"type": "object"}),
                is_destructive: false,
            }
        }

        async fn call(&self, _args: serde_json::Value) -> ToolResult {
            ToolResult::Text("search result".into())
        }
    }

    #[tokio::test]
    async fn continues_across_chunk_turn_limit_and_returns_final_text() {
        let backend = ScriptedBackend::new(vec![
            response("searching once", vec![tool_call("call_1")]),
            response("searching twice", vec![tool_call("call_2")]),
            response("finished", vec![]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("use tools"));
        let mut observer = NoopToolLoopObserver;

        let outcome = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(1).with_max_continuations(2),
            &mut observer,
        )
        .await
        .unwrap();

        assert_eq!(outcome.final_content, "finished");
        assert_eq!(outcome.turns, 3);
        assert!(!outcome.hit_turn_limit);
        assert!(
            !conversation
                .messages
                .iter()
                .any(|message| message.content == "Reached maximum turn limit.")
        );
    }

    #[tokio::test]
    async fn continuation_turns_are_marked_as_automatic_continuations() {
        let backend = ScriptedBackend::new(vec![
            response("searching once", vec![tool_call("call_1")]),
            response("searching twice", vec![tool_call("call_2")]),
            response("finished", vec![]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("use tools"));
        let mut observer = NoopToolLoopObserver;

        assert!(!conversation.request_context.automatic_continuation);

        run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(1).with_max_continuations(2),
            &mut observer,
        )
        .await
        .unwrap();

        // After the loop the conversation is left flagged as an automatic
        // continuation (turns after the first). A fresh user turn resets it.
        assert!(conversation.request_context.automatic_continuation);
    }

    #[tokio::test]
    async fn appends_max_turn_message_only_after_total_guard_is_exhausted() {
        let backend = ScriptedBackend::new(vec![
            response("searching once", vec![tool_call("call_1")]),
            response("searching twice", vec![tool_call("call_2")]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation
            .messages
            .push(ChatMessage::user("keep using tools"));
        let mut observer = NoopToolLoopObserver;

        let outcome = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(1).with_max_continuations(1),
            &mut observer,
        )
        .await
        .unwrap();

        assert_eq!(outcome.final_content, "Reached maximum turn limit.");
        assert_eq!(outcome.turns, 2);
        assert!(outcome.hit_turn_limit);
        assert_eq!(
            conversation
                .messages
                .last()
                .map(|message| message.content.as_str()),
            Some("Reached maximum turn limit.")
        );
    }

    #[tokio::test]
    async fn rejects_model_output_that_exceeds_total_token_budget() {
        let mut first = response("searching", vec![tool_call("call_1")]);
        first.token_usage = 3;
        let mut second = response("finished", vec![]);
        second.token_usage = 3;
        let backend = ScriptedBackend::new(vec![first, second]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("use tools"));

        let failure = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(2).with_max_total_tokens(5),
            &mut NoopToolLoopObserver,
        )
        .await
        .unwrap_err();

        assert!(matches!(
            failure.error,
            LLMError::TokenLimit {
                requested: 6,
                max: 5
            }
        ));
    }

    #[tokio::test]
    async fn tokens_reserved_for_children_lower_the_loops_own_limit() {
        let run = |meter: Arc<TokenMeter>| async move {
            let mut first = response("searching", vec![tool_call("call_1")]);
            first.token_usage = 3;
            let mut second = response("finished", vec![]);
            second.token_usage = 3;
            let backend = ScriptedBackend::new(vec![first, second]);
            let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
            let mut conversation = Conversation::new(None);
            conversation.messages.push(ChatMessage::user("use tools"));
            run_tool_loop(
                &backend,
                &tools,
                &mut conversation,
                ToolLoopConfig::new(2)
                    .with_max_total_tokens(10)
                    .with_meter(meter),
                &mut NoopToolLoopObserver,
            )
            .await
        };

        let unreserved = Arc::new(TokenMeter::default());
        assert!(run(unreserved.clone()).await.is_ok());
        assert_eq!(unreserved.spent(), 6, "the loop records its spend");

        let reserved = Arc::new(TokenMeter::default());
        assert_eq!(reserved.reserve(10, |left| Some(left / 2)), Ok(5));
        let failure = run(reserved).await.unwrap_err();
        assert!(matches!(
            failure.error,
            LLMError::TokenLimit {
                requested: 11,
                max: 10
            }
        ));
    }

    #[test]
    fn a_meter_reserves_only_from_what_spend_and_earlier_reserves_left() {
        let meter = TokenMeter::default();
        meter.record_spent(60);

        assert_eq!(meter.reserve(100, |left| Some(left / 2)), Ok(20));
        assert_eq!(meter.reserve(100, |left| Some(left / 2)), Ok(10));
        assert_eq!(
            meter.reserve(100, |left| (left >= 16).then_some(left)),
            Err(10)
        );
        assert_eq!(
            meter.reserve(100, |left| Some(left + 1)),
            Err(10),
            "never more than is left"
        );
        meter.release(10);
        assert_eq!(meter.reserved(), 20);
        assert_eq!(meter.used(), 80, "spend and what children still hold");
    }

    #[test]
    fn normalizes_legacy_tool_result_after_user_message() {
        let mut messages = vec![
            ChatMessage::assistant_with_tool_calls("running", vec![tool_call("call_1")]),
            ChatMessage::user("explain first"),
            ChatMessage::tool("call_1", "result"),
        ];

        normalize_tool_call_messages(&mut messages);

        assert_eq!(messages[0].role, ChatRole::Assistant);
        assert_eq!(messages[1].role, ChatRole::Tool);
        assert_eq!(messages[1].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(messages[2].role, ChatRole::User);
        assert_eq!(messages[2].content, "explain first");
    }

    #[test]
    fn normalizes_multiple_tool_results_before_deferred_users() {
        let mut messages = vec![
            ChatMessage::assistant_with_tool_calls(
                "running",
                vec![tool_call("call_1"), tool_call("call_2")],
            ),
            ChatMessage::user("why call one?"),
            ChatMessage::tool("call_1", "one"),
            ChatMessage::user("why call two?"),
            ChatMessage::tool("call_2", "two"),
        ];

        normalize_tool_call_messages(&mut messages);

        assert_eq!(messages[0].role, ChatRole::Assistant);
        assert_eq!(messages[1].role, ChatRole::Tool);
        assert_eq!(messages[1].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(messages[2].role, ChatRole::Tool);
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("call_2"));
        assert_eq!(messages[3].role, ChatRole::User);
        assert_eq!(messages[3].content, "why call one?");
        assert_eq!(messages[4].role, ChatRole::User);
        assert_eq!(messages[4].content, "why call two?");
    }

    #[test]
    fn leaves_missing_tool_result_history_unchanged() {
        let mut messages = vec![
            ChatMessage::assistant_with_tool_calls(
                "running",
                vec![tool_call("call_1"), tool_call("call_2")],
            ),
            ChatMessage::user("explain first"),
            ChatMessage::tool("call_1", "one"),
        ];

        normalize_tool_call_messages(&mut messages);

        assert_eq!(messages[0].role, ChatRole::Assistant);
        assert_eq!(messages[1].role, ChatRole::User);
        assert_eq!(messages[2].role, ChatRole::Tool);
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("call_1"));
    }

    struct PressureObserver {
        warnings: Vec<(u64, u8)>,
    }

    #[async_trait]
    impl ToolLoopObserver for PressureObserver {
        async fn on_context_pressure(&mut self, estimated_tokens: u64, percent: u8) {
            self.warnings.push((estimated_tokens, percent));
        }
    }

    #[tokio::test]
    async fn warns_at_eighty_percent_and_stops_before_ninety_five() {
        let backend = ScriptedBackend::new(vec![response("done", Vec::new())]);
        let mut warning_conversation = Conversation::new(None);
        warning_conversation
            .messages
            .push(ChatMessage::user("x".repeat(32)));
        let warning_estimate = estimate_conversation_tokens(&warning_conversation, &[]);
        let warning_window = warning_estimate.saturating_mul(100).saturating_div(90);
        warning_conversation.request_context.context_window = Some(warning_window);
        let warning_percent = warning_estimate
            .saturating_mul(100)
            .saturating_div(warning_window) as u8;
        let mut observer = PressureObserver {
            warnings: Vec::new(),
        };
        run_tool_loop(
            &backend,
            &[],
            &mut warning_conversation,
            ToolLoopConfig::new(1),
            &mut observer,
        )
        .await
        .unwrap();
        assert!((80..95).contains(&warning_percent));
        assert_eq!(observer.warnings, vec![(warning_estimate, warning_percent)]);

        let guarded_backend = ScriptedBackend::new(vec![response("must not run", Vec::new())]);
        let mut guarded = Conversation::new(None);
        guarded.messages.push(ChatMessage::user("x".repeat(36)));
        let guarded_estimate = estimate_conversation_tokens(&guarded, &[]);
        guarded.request_context.context_window =
            Some(guarded_estimate.saturating_mul(100).saturating_div(95));
        let error = run_tool_loop(
            &guarded_backend,
            &[],
            &mut guarded,
            ToolLoopConfig::new(1),
            &mut NoopToolLoopObserver,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("Context overflow"));
        assert_eq!(guarded_backend.remaining(), 1);
    }

    /// Runs one turn over a conversation filled to ~60% of its window and
    /// returns the pressure warnings the observer saw.
    async fn warnings_at_sixty_percent(config: ToolLoopConfig) -> Vec<(u64, u8)> {
        let backend = ScriptedBackend::new(vec![response("done", Vec::new())]);
        let mut conversation = Conversation::new(None);
        conversation
            .messages
            .push(ChatMessage::user("x".repeat(32)));
        let estimate = estimate_conversation_tokens(&conversation, &[]);
        conversation.request_context.context_window =
            Some(estimate.saturating_mul(100).saturating_div(60));
        let mut observer = PressureObserver {
            warnings: Vec::new(),
        };
        run_tool_loop(&backend, &[], &mut conversation, config, &mut observer)
            .await
            .unwrap();
        observer.warnings
    }

    #[tokio::test]
    async fn configured_warning_percent_fires_below_the_default() {
        let warnings =
            warnings_at_sixty_percent(ToolLoopConfig::new(1).with_context_warning_percent(51))
                .await;
        assert_eq!(warnings.len(), 1);
        assert!((51..DEFAULT_CONTEXT_WARNING_PERCENT).contains(&warnings[0].1));
    }

    #[tokio::test]
    async fn default_warning_percent_stays_quiet_at_sixty_percent() {
        assert!(
            warnings_at_sixty_percent(ToolLoopConfig::new(1))
                .await
                .is_empty()
        );
    }

    #[test]
    fn warning_percent_stays_below_the_overflow_cutoff() {
        let capped = ToolLoopConfig::new(1).with_context_warning_percent(CONTEXT_OVERFLOW_PERCENT);
        assert_eq!(capped.context_warning_percent, CONTEXT_OVERFLOW_PERCENT - 1);

        let kept = ToolLoopConfig::new(1).with_context_warning_percent(60);
        assert_eq!(kept.context_warning_percent, 60);
    }

    #[tokio::test]
    async fn the_highest_configurable_threshold_still_warns_before_overflow() {
        let backend = ScriptedBackend::new(vec![response("done", Vec::new())]);
        let mut conversation = Conversation::new(None);
        conversation
            .messages
            .push(ChatMessage::user("x".repeat(400)));
        let estimate = estimate_conversation_tokens(&conversation, &[]);
        // ~94% full: below the overflow cutoff, at the capped warning.
        conversation.request_context.context_window =
            Some(estimate.saturating_mul(100).saturating_div(94));
        let mut observer = PressureObserver {
            warnings: Vec::new(),
        };

        run_tool_loop(
            &backend,
            &[],
            &mut conversation,
            ToolLoopConfig::new(1).with_context_warning_percent(95),
            &mut observer,
        )
        .await
        .unwrap();

        assert_eq!(observer.warnings.len(), 1);
        assert_eq!(observer.warnings[0].1, 94);
    }

    /// Hands out queued messages before turns and follow-ups after answers.
    #[derive(Default)]
    struct SteeringObserver {
        before_turn: VecDeque<Vec<String>>,
        after_answer: VecDeque<Vec<String>>,
    }

    #[async_trait]
    impl ToolLoopObserver for SteeringObserver {
        async fn take_user_messages(&mut self) -> Vec<String> {
            self.before_turn.pop_front().unwrap_or_default()
        }

        async fn continue_after_answer(
            &mut self,
            _response: &ChatResponse,
        ) -> Result<Vec<String>, ChatFailure> {
            Ok(self.after_answer.pop_front().unwrap_or_default())
        }
    }

    #[tokio::test]
    async fn user_messages_reach_the_next_model_turn() {
        let backend = ScriptedBackend::new(vec![
            response("searching", vec![tool_call("call_1")]),
            response("finished", vec![]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("use tools"));
        let mut observer = SteeringObserver {
            before_turn: VecDeque::from([vec![], vec!["also check the docs".to_string()]]),
            ..SteeringObserver::default()
        };

        run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(5),
            &mut observer,
        )
        .await
        .unwrap();

        let seen = backend.user_messages.lock().unwrap().clone();
        assert_eq!(seen[0], vec!["use tools"]);
        assert_eq!(seen[1], vec!["use tools", "also check the docs"]);
    }

    #[tokio::test]
    async fn a_follow_up_after_an_answer_continues_the_loop() {
        let backend = ScriptedBackend::new(vec![
            response("first answer", vec![]),
            response("second answer", vec![]),
        ]);
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("start"));
        let mut observer = SteeringObserver {
            after_answer: VecDeque::from([vec!["now shorter".to_string()]]),
            ..SteeringObserver::default()
        };

        let outcome = run_tool_loop(
            &backend,
            &[],
            &mut conversation,
            ToolLoopConfig::new(5),
            &mut observer,
        )
        .await
        .unwrap();

        assert_eq!(outcome.final_content, "second answer");
        assert_eq!(outcome.turns, 2);
        let seen = backend.user_messages.lock().unwrap().clone();
        assert_eq!(seen[1], vec!["start", "now shorter"]);
        let roles: Vec<_> = conversation.messages.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            vec![
                ChatRole::User,
                ChatRole::Assistant,
                ChatRole::User,
                ChatRole::Assistant
            ]
        );
    }

    #[tokio::test]
    async fn without_a_follow_up_the_first_answer_ends_the_loop() {
        let backend = ScriptedBackend::new(vec![
            response("only answer", vec![]),
            response("never asked for", vec![]),
        ]);
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("start"));

        let outcome = run_tool_loop(
            &backend,
            &[],
            &mut conversation,
            ToolLoopConfig::new(5),
            &mut SteeringObserver::default(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.final_content, "only answer");
        assert_eq!(backend.remaining(), 1);
    }
}
