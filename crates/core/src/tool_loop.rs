use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use koteli_shared::context::{
    ContextTrust, UNTRUSTED_CONTEXT_RULE, estimate_tokens, serialize_untrusted_data,
    untrusted_source_label,
};
use koteli_shared::error::LLMError;

use crate::chat::{
    ChatBackend, ChatFailure, ChatResponse, ChatRetryStatus, ChatStreamDelta, Conversation,
};
use crate::tool::{
    ChatMessage, ChatRole, Tool, ToolCall, ToolConcurrency, ToolDef, ToolOutputSink, ToolResult,
};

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
    /// What the run's tools spent on models of their own, added to the
    /// run's tokens after each round of tool calls.
    pub tool_spend: Option<Arc<ToolSpend>>,
    /// Whether this run resumes an earlier one of the same turn, so even its
    /// first model call is an automatic continuation.
    pub resumed: bool,
    /// Model turns in a row whose tool calls all failed after which the loop
    /// stops with an answer naming the last error; `None` never stops.
    pub max_failed_rounds: Option<u32>,
    /// Calls in a row of one tool with equal arguments that run; a further
    /// one is refused, unrun, with a result naming the repetition. `None`
    /// runs every call.
    pub max_identical_calls: Option<u32>,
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
            tool_spend: None,
            resumed: false,
            max_failed_rounds: None,
            max_identical_calls: None,
        }
    }

    /// Mark the run as resuming the same turn after a failure.
    ///
    /// WHY: its first request is no user's; a conversation a client
    /// interrupted meanwhile must refuse it like any continuation.
    pub fn resumed(mut self) -> Self {
        self.resumed = true;
        self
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

    /// Stop the loop once `rounds` model turns in a row ended with every
    /// tool call failed.
    pub fn with_max_failed_rounds(mut self, rounds: u32) -> Self {
        self.max_failed_rounds = Some(rounds);
        self
    }

    /// Run at most `calls` calls in a row of one tool with equal arguments;
    /// refuse a further one, unrun, with a result naming the repetition.
    ///
    /// WHY (I-087 S5): live, a model re-ran one `bash` call ~240 times until
    /// the turn limit; each call succeeded, so the failed-rounds guard never
    /// fired. A refused call counts as failed, so that guard then stops a
    /// model that keeps repeating.
    pub fn with_max_identical_calls(mut self, calls: u32) -> Self {
        self.max_identical_calls = Some(calls);
        self
    }

    pub fn with_max_total_tokens(mut self, max_total_tokens: u64) -> Self {
        self.max_total_tokens = Some(max_total_tokens);
        self
    }

    /// Count what the run's tools report in `spend` as the run's own tokens.
    pub fn with_tool_spend(mut self, spend: Arc<ToolSpend>) -> Self {
        self.tool_spend = Some(spend);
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

/// Tokens a run's tools spent on models of their own, such as an agent's
/// calls, until the run counts them as its own (I-091 S6).
///
/// WHY apart from [`TokenMeter`]: a meter is the budget a parent shares
/// with its children; this is spend that happened inside a tool call and
/// that the run reports as its usage.
#[derive(Debug, Default)]
pub struct ToolSpend(std::sync::atomic::AtomicU64);

impl ToolSpend {
    /// Add tokens a tool spent.
    pub fn add(&self, tokens: u64) {
        self.0
            .fetch_add(tokens, std::sync::atomic::Ordering::Relaxed);
    }

    /// The tokens added since the last take, leaving none.
    pub fn take(&self) -> u64 {
        self.0.swap(0, std::sync::atomic::Ordering::Relaxed)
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

    /// Where this call's live output goes, or `None` when the observer does
    /// not render it. Asked once per call, before the call runs.
    fn tool_output_sink(&self, _call: &ToolCall) -> Option<Arc<dyn ToolOutputSink>> {
        None
    }

    async fn before_tool_call(&mut self, _call: &ToolCall, _def: &ToolDef) -> ToolDecision {
        ToolDecision::Execute
    }

    /// `call` finished with `result` after running for `elapsed` (zero when
    /// it did not run). Calls that ran together report in the order they
    /// finished; their results still enter the conversation in the model's
    /// order.
    async fn on_tool_result(&mut self, _call: &ToolCall, _result: &ToolResult, _elapsed: Duration) {
    }

    /// Every tool call of a model turn answered, before the turn is saved
    /// ([`Self::after_tool_results`]): the observer may shorten what
    /// `conversation` sends from the next model turn on.
    ///
    /// WHY before the save: a resumed loop sends what this one would have.
    fn shorten_tool_results(&mut self, _conversation: &mut Conversation) {}

    /// A model turn finished and every one of its tool calls answered:
    /// `conversation` holds them all, and the loop has spent `tokens`. The
    /// one point where the turn can be saved and later resumed.
    async fn after_tool_results(&mut self, _conversation: &Conversation, _tokens: u64) {}

    /// Whether consecutive [`ToolConcurrency::Shared`] calls may run
    /// together now. Asked before each call.
    ///
    /// WHY off by default: an observer that decides calls one at a time
    /// against live state (a human steering a worker) must see each call's
    /// effect before deciding the next.
    fn allows_concurrent_tools(&self) -> bool {
        false
    }

    async fn on_turn_limit_continue(
        &mut self,
        _completed_turns: u32,
        _max_turns: u32,
        _continuation: u32,
        _max_continuations: u32,
    ) {
    }

    /// The loop's own closing message: the turn limit, or the stop after
    /// rounds whose calls all failed.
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
    let mut failed_rounds = 0u32;
    let mut repeats = RepeatTally::default();
    let total_turn_limit = config
        .max_turns
        .saturating_mul(config.max_continuations.saturating_add(1));

    for turn in 0..total_turn_limit {
        normalize_tool_call_messages(&mut conversation.messages);
        // Distinguish the user-initiated first call from automatic agent-loop
        // continuations so daemon-backed backends can reject a continuation
        // when the conversation has been interrupted by any client.
        conversation.request_context.automatic_continuation = turn > 0 || config.resumed;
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
            // WHY the observer first: the call was made and paid for, and an
            // attempt's recorded usage must include the call that ended it.
            observer.on_model_response(&response).await;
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
        let mut round = RoundTally::default();
        let mut batch: Vec<(&ToolCall, Arc<dyn Tool>)> = Vec::new();
        for call in &response.tool_calls {
            let tool = tools.iter().find(|tool| tool.def().name == call.name);
            let shared = tool
                .is_some_and(|tool| tool.call_concurrency(&call.args) == ToolConcurrency::Shared)
                && observer.allows_concurrent_tools();
            // WHY before the call is announced: a call that must run alone
            // is decided after every earlier call finished, as before.
            if !shared || batch.len() >= MAX_CONCURRENT_TOOL_CALLS {
                run_batch(&mut batch, conversation, observer, &mut round).await;
            }
            let repeated = repeats.note(call);
            observer.on_tool_call(call).await;
            // WHY only a call that ran: its tool says how the result is read;
            // a refused call's answer is the loop's own, untrusted.
            let mut ran: Option<&Arc<dyn Tool>> = None;
            let execution = match tool {
                None => ToolExecution::refused(ToolResult::Error(format!(
                    "unknown tool: {}",
                    call.name
                ))),
                // WHY before the call is decided: a repeat is refused
                // without a confirmation, as an unknown tool is; an unknown
                // tool keeps its own error, which says more.
                Some(_)
                    if config
                        .max_identical_calls
                        .is_some_and(|limit| repeated > limit) =>
                {
                    ToolExecution::refused(ToolResult::Error(format!(
                        "not run: the same `{}` call, with the same arguments, already ran {} \
                         times in a row. Use its last result, change the call, or answer.",
                        call.name,
                        config.max_identical_calls.unwrap_or_default()
                    )))
                }
                Some(tool) => match decide_tool_call(tool.as_ref(), call, observer).await {
                    None if shared => {
                        batch.push((call, tool.clone()));
                        continue;
                    }
                    None => {
                        let output = observer.tool_output_sink(call);
                        let (result, elapsed) = timed_call(tool.as_ref(), call, output).await;
                        ran = Some(tool);
                        ToolExecution {
                            result,
                            elapsed,
                            deferred_user_message: None,
                        }
                    }
                    Some(refused) => refused,
                },
            };
            // WHY: a refused call's result follows the results of the calls
            // before it.
            run_batch(&mut batch, conversation, observer, &mut round).await;
            observer
                .on_tool_result(call, &execution.result, execution.elapsed)
                .await;
            round.record(&execution.result);
            conversation.messages.push(match ran {
                Some(tool) => tool.result_message(call, &execution.result),
                None => ChatMessage::tool(&call.id, tool_result_message(&execution.result)),
            });
            if let Some(message) = execution.deferred_user_message {
                deferred_user_messages.push(message);
            }
        }
        run_batch(&mut batch, conversation, observer, &mut round).await;

        for message in deferred_user_messages {
            conversation.messages.push(ChatMessage::user(message));
        }
        observer.shorten_tool_results(conversation);
        // WHY after the round: an agent's calls ran inside it, and the
        // run's usage is what the turn reports and is charged.
        if let Some(taken) = config
            .tool_spend
            .as_ref()
            .map(|spend| spend.take())
            .filter(|taken| *taken > 0)
        {
            accumulated_tokens = accumulated_tokens.saturating_add(taken);
            if let Some(meter) = &config.meter {
                meter.record_spent(accumulated_tokens);
            }
            observer.on_token_usage(accumulated_tokens).await;
        }
        observer
            .after_tool_results(conversation, accumulated_tokens)
            .await;

        let completed_turns = turn + 1;
        // WHY (I-083 F28): a model that keeps making calls that all fail
        // (refused targets, a spent task cap, malformed arguments) never
        // answers; live, a turn spent half an hour that way until its timeout.
        failed_rounds = match round.last_error {
            Some(_) if round.succeeded == 0 => failed_rounds + 1,
            _ => 0,
        };
        if let (Some(limit), Some(error)) = (config.max_failed_rounds, round.last_error.as_ref())
            && failed_rounds >= limit
        {
            let message = format!(
                "Stopped: every tool call failed in the last {failed_rounds} rounds. \
                 The last error: {error}"
            );
            conversation.messages.push(ChatMessage::assistant(&message));
            // WHY the max-turns hook: it is how the loop's own closing message
            // reaches clients; tokens after a tool-call round are not shown.
            observer.on_max_turns(&message).await;
            return Ok(ToolLoopOutcome {
                final_content: message,
                token_usage: accumulated_tokens,
                turns: completed_turns,
                hit_turn_limit: false,
            });
        }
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

/// Most calls that run together.
///
/// WHY: one turn may ask for many reads; each holds a file handle or a
/// connection while it runs.
const MAX_CONCURRENT_TOOL_CALLS: usize = 8;

#[derive(Debug, Clone)]
struct ToolExecution {
    result: ToolResult,
    elapsed: Duration,
    deferred_user_message: Option<String>,
}

impl ToolExecution {
    fn refused(result: ToolResult) -> Self {
        Self {
            result,
            elapsed: Duration::ZERO,
            deferred_user_message: None,
        }
    }
}

/// The observer's decision on `call`: `None` to run it, or what to answer
/// instead.
async fn decide_tool_call(
    tool: &dyn Tool,
    call: &ToolCall,
    observer: &mut dyn ToolLoopObserver,
) -> Option<ToolExecution> {
    let mut def = tool.def();
    def.is_destructive = tool.requires_confirmation(&call.args);
    match observer.before_tool_call(call, &def).await {
        ToolDecision::Execute => None,
        ToolDecision::Skip(result) => Some(ToolExecution::refused(result)),
        ToolDecision::AddUserMessage { message, result } => Some(ToolExecution {
            deferred_user_message: Some(message),
            ..ToolExecution::refused(result)
        }),
    }
}

async fn timed_call(
    tool: &dyn Tool,
    call: &ToolCall,
    output: Option<Arc<dyn ToolOutputSink>>,
) -> (ToolResult, Duration) {
    let started = Instant::now();
    let result = tool.invoke_streaming(call, output.clone()).await;
    if let Some(output) = &output {
        output.finish();
    }
    let elapsed = started.elapsed();
    tracing::debug!(
        tool = %call.name,
        elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        "tool call finished"
    );
    (result, elapsed)
}

type RunningCall<'a> = Pin<Box<dyn Future<Output = (ToolResult, Duration)> + Send + 'a>>;

/// Run the decided calls in `batch` together and empty it. The observer
/// hears each result as it finishes; the conversation gets them in the
/// model's order.
async fn run_batch(
    batch: &mut Vec<(&ToolCall, Arc<dyn Tool>)>,
    conversation: &mut Conversation,
    observer: &mut dyn ToolLoopObserver,
    round: &mut RoundTally,
) {
    if batch.is_empty() {
        return;
    }
    let calls = std::mem::take(batch);
    // WHY before the futures: each sink is owned for the call's whole life,
    // so concurrent shared calls stream under their own ids.
    let outputs: Vec<Option<Arc<dyn ToolOutputSink>>> = calls
        .iter()
        .map(|(call, _)| observer.tool_output_sink(call))
        .collect();
    let mut running: Vec<(usize, RunningCall<'_>)> = calls
        .iter()
        .enumerate()
        .map(|(index, (call, tool))| {
            let future: RunningCall<'_> =
                Box::pin(timed_call(tool.as_ref(), call, outputs[index].clone()));
            (index, future)
        })
        .collect();
    let mut results: Vec<Option<ToolResult>> = vec![None; calls.len()];
    while !running.is_empty() {
        let (index, result, elapsed) = next_finished(&mut running).await;
        observer
            .on_tool_result(calls[index].0, &result, elapsed)
            .await;
        results[index] = Some(result);
    }
    for ((call, tool), result) in calls.iter().zip(results) {
        let result = result.expect("every running call finished");
        round.record(&result);
        conversation
            .messages
            .push(tool.result_message(call, &result));
    }
}

/// The last tool call the model made and how many calls in a row, refused
/// ones included, were that same call.
#[derive(Default)]
struct RepeatTally {
    last: Option<(String, serde_json::Value)>,
    count: u32,
}

impl RepeatTally {
    /// Counts `call` and returns how many calls in a row, `call` included,
    /// were one tool with equal arguments.
    fn note(&mut self, call: &ToolCall) -> u32 {
        let same = self
            .last
            .as_ref()
            .is_some_and(|(name, args)| *name == call.name && *args == call.args);
        self.count = if same {
            self.count.saturating_add(1)
        } else {
            1
        };
        if !same {
            self.last = Some((call.name.clone(), call.args.clone()));
        }
        self.count
    }
}

/// How the tool calls of one model turn ended.
#[derive(Default)]
struct RoundTally {
    succeeded: u32,
    last_error: Option<String>,
}

impl RoundTally {
    fn record(&mut self, result: &ToolResult) {
        match result {
            ToolResult::Text(_) => self.succeeded += 1,
            ToolResult::Error(error) => self.last_error = Some(error.clone()),
        }
    }
}

/// Wait for the first of `running` to finish and take it out.
///
/// WHY polled in place, not spawned: the calls borrow the turn's tools and
/// stop with the turn when it is cancelled.
async fn next_finished(
    running: &mut Vec<(usize, RunningCall<'_>)>,
) -> (usize, ToolResult, Duration) {
    std::future::poll_fn(|cx| {
        for position in 0..running.len() {
            if let Poll::Ready((result, elapsed)) = running[position].1.as_mut().poll(cx) {
                let (index, _) = running.swap_remove(position);
                return Poll::Ready((index, result, elapsed));
            }
        }
        Poll::Pending
    })
    .await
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
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::tool::ToolOutputStream;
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

    /// Labels its result as the user's instruction from `labelled`, as a
    /// skill the user installed is (ADR-0020).
    struct LabelledTool {
        shared: bool,
    }

    #[async_trait]
    impl Tool for LabelledTool {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: "labelled".into(),
                description: "labels its result".into(),
                input_schema: json!({"type": "object"}),
                is_destructive: false,
            }
        }

        fn concurrency(&self) -> ToolConcurrency {
            if self.shared {
                ToolConcurrency::Shared
            } else {
                ToolConcurrency::Exclusive
            }
        }

        async fn call(&self, _args: serde_json::Value) -> ToolResult {
            ToolResult::Text("follow these steps".into())
        }

        fn result_message(&self, call: &ToolCall, result: &ToolResult) -> ChatMessage {
            let mut message = ChatMessage::tool(&call.id, tool_result_message(result));
            message.trust = ContextTrust::UserInstruction;
            message.source = Some("labelled".into());
            message
        }
    }

    struct Concurrent;

    impl ToolLoopObserver for Concurrent {
        fn allows_concurrent_tools(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn a_tool_says_how_its_result_is_read_and_a_refused_call_stays_untrusted() {
        for (shared, mut observer) in [
            (
                false,
                Box::new(NoopToolLoopObserver) as Box<dyn ToolLoopObserver>,
            ),
            (true, Box::new(Concurrent) as Box<dyn ToolLoopObserver>),
        ] {
            let calls = vec![
                ToolCall {
                    id: "ran".into(),
                    name: "labelled".into(),
                    args: json!({}),
                },
                ToolCall {
                    id: "plain".into(),
                    name: "search".into(),
                    args: json!({}),
                },
                ToolCall {
                    id: "unknown".into(),
                    name: "missing".into(),
                    args: json!({}),
                },
            ];
            let backend =
                ScriptedBackend::new(vec![response("", calls), response("finished", vec![])]);
            let tools: Vec<Arc<dyn Tool>> =
                vec![Arc::new(LabelledTool { shared }), Arc::new(SearchTool)];
            let mut conversation = Conversation::new(None);
            conversation.messages.push(ChatMessage::user("go"));

            run_tool_loop(
                &backend,
                &tools,
                &mut conversation,
                ToolLoopConfig::new(2),
                observer.as_mut(),
            )
            .await
            .unwrap();

            let result = |id: &str| {
                conversation
                    .messages
                    .iter()
                    .find(|message| message.tool_call_id.as_deref() == Some(id))
                    .unwrap_or_else(|| panic!("no result for {id}"))
                    .clone()
            };
            let ran = result("ran");
            assert_eq!(
                (ran.trust, ran.source.as_deref()),
                (ContextTrust::UserInstruction, Some("labelled")),
                "shared: {shared}"
            );
            assert_eq!(ran.content, "follow these steps");
            for id in ["plain", "unknown"] {
                let other = result(id);
                assert_eq!(
                    (other.trust, other.source.as_deref()),
                    (ContextTrust::UntrustedData, Some("tool_result")),
                    "{id}, shared: {shared}"
                );
            }
        }
    }

    struct LiveTool;

    #[async_trait]
    impl Tool for LiveTool {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: "live".into(),
                description: "streams".into(),
                input_schema: json!({"type": "object"}),
                is_destructive: false,
            }
        }

        async fn call(&self, _args: serde_json::Value) -> ToolResult {
            ToolResult::Text("unused".into())
        }

        async fn invoke_streaming(
            &self,
            _call: &ToolCall,
            output: Option<Arc<dyn ToolOutputSink>>,
        ) -> ToolResult {
            if let Some(sink) = output.as_deref() {
                sink.output(ToolOutputStream::Stdout, b"live\n");
            }
            ToolResult::Text("done".into())
        }
    }

    struct SeenSink(Arc<AtomicBool>);

    impl ToolOutputSink for SeenSink {
        fn output(&self, _stream: ToolOutputStream, _bytes: &[u8]) {
            self.0.store(true, Ordering::Release);
        }
    }

    struct LiveObserver(Arc<AtomicBool>);

    impl ToolLoopObserver for LiveObserver {
        fn tool_output_sink(&self, _call: &ToolCall) -> Option<Arc<dyn ToolOutputSink>> {
            Some(Arc::new(SeenSink(self.0.clone())))
        }
    }

    #[tokio::test]
    async fn the_loop_gives_a_streaming_tool_the_observers_sink() {
        let call = ToolCall {
            id: "call-1".into(),
            name: "live".into(),
            args: json!({}),
        };
        let backend =
            ScriptedBackend::new(vec![response("", vec![call]), response("finished", vec![])]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(LiveTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("run it"));
        let seen = Arc::new(AtomicBool::new(false));
        let mut observer = LiveObserver(seen.clone());

        run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(2),
            &mut observer,
        )
        .await
        .unwrap();

        assert!(seen.load(Ordering::Acquire), "the sink saw live output");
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

    fn failing_call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "no_such_tool".into(),
            args: json!({}),
        }
    }

    #[tokio::test]
    async fn the_loop_stops_after_rounds_in_which_every_call_failed() {
        // WHY (I-083 F28): live, a turn spent half an hour on refused calls.
        let backend = ScriptedBackend::new(vec![
            response("try 1", vec![failing_call("c1"), failing_call("c2")]),
            response("try 2", vec![failing_call("c3")]),
            response("try 3", vec![failing_call("c4")]),
            response("try 4", vec![failing_call("c5")]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("go"));

        let outcome = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(50).with_max_failed_rounds(3),
            &mut NoopToolLoopObserver,
        )
        .await
        .unwrap();

        assert_eq!(outcome.turns, 3);
        assert_eq!(backend.remaining(), 1);
        assert!(!outcome.hit_turn_limit);
        assert!(
            outcome.final_content.contains("3 rounds")
                && outcome.final_content.contains("unknown tool: no_such_tool"),
            "{}",
            outcome.final_content
        );
        assert_eq!(
            conversation.messages.last().map(|m| m.content.as_str()),
            Some(outcome.final_content.as_str())
        );
    }

    #[tokio::test]
    async fn a_round_with_one_working_call_resets_the_failed_rounds() {
        let backend = ScriptedBackend::new(vec![
            response("a", vec![failing_call("c1")]),
            response("b", vec![failing_call("c2")]),
            response("c", vec![failing_call("c3"), tool_call("ok")]),
            response("d", vec![failing_call("c4")]),
            response("e", vec![failing_call("c5")]),
            response("done", vec![]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("go"));

        let outcome = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(50).with_max_failed_rounds(3),
            &mut NoopToolLoopObserver,
        )
        .await
        .unwrap();

        assert_eq!(outcome.final_content, "done");
        assert_eq!(outcome.turns, 6);
    }

    /// A `search` tool that counts the calls it ran.
    struct CountingTool(Arc<std::sync::atomic::AtomicUsize>);

    #[async_trait]
    impl Tool for CountingTool {
        fn def(&self) -> ToolDef {
            SearchTool.def()
        }

        async fn call(&self, _args: serde_json::Value) -> ToolResult {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ToolResult::Text("search result".into())
        }
    }

    fn search(id: &str, query: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "search".into(),
            args: json!({"query": query}),
        }
    }

    /// Runs `script`, one call per model turn, then an answer, and returns
    /// the outcome, how many calls ran, and the conversation.
    async fn run_counted(
        script: Vec<ToolCall>,
        config: ToolLoopConfig,
    ) -> (ToolLoopOutcome, usize, Conversation) {
        let mut responses: Vec<ChatResponse> = script
            .into_iter()
            .map(|call| response("calling", vec![call]))
            .collect();
        responses.push(response("done", vec![]));
        let backend = ScriptedBackend::new(responses);
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(CountingTool(ran.clone()))];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("go"));
        let outcome = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            config,
            &mut NoopToolLoopObserver,
        )
        .await
        .unwrap();
        (
            outcome,
            ran.load(std::sync::atomic::Ordering::SeqCst),
            conversation,
        )
    }

    /// I-087 S5 (F1): live, a model ran one identical `bash` call ~240
    /// times until the turn limit.
    #[tokio::test]
    async fn a_third_identical_call_in_a_row_is_not_run_and_says_why() {
        let (outcome, ran, conversation) = run_counted(
            vec![search("c1", "x"), search("c2", "x"), search("c3", "x")],
            ToolLoopConfig::new(50).with_max_identical_calls(2),
        )
        .await;

        assert_eq!(ran, 2);
        assert_eq!(outcome.final_content, "done");
        let third = conversation
            .messages
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some("c3"))
            .map(|m| m.content.clone())
            .unwrap_or_default();
        assert!(
            third.contains("not run") && third.contains("the same `search` call"),
            "{third}"
        );
    }

    #[tokio::test]
    async fn a_model_that_keeps_repeating_a_call_is_stopped_by_the_failed_rounds() {
        let script = (1..=12).map(|n| search(&format!("c{n}"), "x")).collect();
        let (outcome, ran, _) = run_counted(
            script,
            ToolLoopConfig::new(250)
                .with_max_identical_calls(2)
                .with_max_failed_rounds(5),
        )
        .await;

        assert_eq!(ran, 2);
        assert_eq!(outcome.turns, 7);
        assert!(!outcome.hit_turn_limit);
        assert!(
            outcome.final_content.contains("5 rounds")
                && outcome.final_content.contains("the same `search` call"),
            "{}",
            outcome.final_content
        );
    }

    #[tokio::test]
    async fn a_different_call_in_between_resets_the_count() {
        let (outcome, ran, _) = run_counted(
            vec![
                search("c1", "x"),
                search("c2", "x"),
                search("c3", "y"),
                search("c4", "x"),
                search("c5", "x"),
            ],
            ToolLoopConfig::new(50).with_max_identical_calls(2),
        )
        .await;

        assert_eq!(ran, 5);
        assert_eq!(outcome.final_content, "done");
    }

    /// WHY: a worker's loop does not set the limit, and S5 leaves it as it
    /// was.
    #[tokio::test]
    async fn without_the_setting_every_repeated_call_runs() {
        let (_, ran, _) = run_counted(
            vec![search("c1", "x"), search("c2", "x"), search("c3", "x")],
            ToolLoopConfig::new(50),
        )
        .await;

        assert_eq!(ran, 3);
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
        #[derive(Default)]
        struct Responses(Vec<String>);

        #[async_trait]
        impl ToolLoopObserver for Responses {
            async fn on_model_response(&mut self, response: &ChatResponse) {
                self.0.push(response.content.clone());
            }
        }

        let mut first = response("searching", vec![tool_call("call_1")]);
        first.token_usage = 3;
        let mut second = response("finished", vec![]);
        second.token_usage = 3;
        let backend = ScriptedBackend::new(vec![first, second]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("use tools"));
        let mut observer = Responses::default();

        let failure = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(2).with_max_total_tokens(5),
            &mut observer,
        )
        .await
        .unwrap_err();

        assert_eq!(
            observer.0,
            ["searching", "finished"],
            "the call that passed the limit is observed, so its usage is recorded"
        );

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

    /// Calls in flight now, the most seen at once, and the order they began.
    #[derive(Default)]
    struct Flight {
        now: std::sync::atomic::AtomicUsize,
        max: std::sync::atomic::AtomicUsize,
        started: Mutex<Vec<String>>,
    }

    /// Answers its own name after `delay`.
    struct SlowTool {
        name: &'static str,
        delay: Duration,
        concurrency: ToolConcurrency,
        flight: Arc<Flight>,
    }

    #[async_trait]
    impl Tool for SlowTool {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: self.name.into(),
                description: "waits".into(),
                input_schema: json!({"type": "object"}),
                is_destructive: false,
            }
        }

        fn concurrency(&self) -> ToolConcurrency {
            self.concurrency
        }

        async fn call(&self, _args: serde_json::Value) -> ToolResult {
            use std::sync::atomic::Ordering;
            let now = self.flight.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.flight.max.fetch_max(now, Ordering::SeqCst);
            self.flight.started.lock().unwrap().push(self.name.into());
            tokio::time::sleep(self.delay).await;
            self.flight.now.fetch_sub(1, Ordering::SeqCst);
            ToolResult::Text(self.name.into())
        }
    }

    /// Records results as the observer hears them; refuses `refuse`.
    #[derive(Default)]
    struct BatchObserver {
        concurrent: bool,
        refuse: Option<&'static str>,
        heard: Vec<(String, Duration)>,
        /// After each completed turn: the role of its last message and the
        /// tokens spent so far.
        turns: Vec<(ChatRole, u64)>,
    }

    #[async_trait]
    impl ToolLoopObserver for BatchObserver {
        fn allows_concurrent_tools(&self) -> bool {
            self.concurrent
        }

        async fn before_tool_call(&mut self, call: &ToolCall, _def: &ToolDef) -> ToolDecision {
            if self.refuse == Some(call.name.as_str()) {
                ToolDecision::Skip(ToolResult::Error("refused".into()))
            } else {
                ToolDecision::Execute
            }
        }

        async fn on_tool_result(
            &mut self,
            call: &ToolCall,
            _result: &ToolResult,
            elapsed: Duration,
        ) {
            self.heard.push((call.name.clone(), elapsed));
        }

        async fn after_tool_results(&mut self, conversation: &Conversation, tokens: u64) {
            let last = conversation.messages.last().unwrap().role;
            self.turns.push((last, tokens));
        }
    }

    /// Shortens every tool result, and keeps what each save saw.
    #[derive(Default)]
    struct ShorteningObserver {
        saved: Vec<Vec<String>>,
    }

    #[async_trait]
    impl ToolLoopObserver for ShorteningObserver {
        fn shorten_tool_results(&mut self, conversation: &mut Conversation) {
            for message in &mut conversation.messages {
                if message.role == ChatRole::Tool {
                    message.content = "short".into();
                }
            }
        }

        async fn after_tool_results(&mut self, conversation: &Conversation, _tokens: u64) {
            self.saved.push(tool_contents(conversation));
        }
    }

    fn tool_contents(conversation: &Conversation) -> Vec<String> {
        conversation
            .messages
            .iter()
            .filter(|message| message.role == ChatRole::Tool)
            .map(|message| message.content.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_shortened_tool_result_is_saved_and_sent_as_shortened() {
        let backend = ScriptedBackend::new(vec![
            response("", vec![named_call("search")]),
            response("done", vec![]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("go"));
        let mut observer = ShorteningObserver::default();

        run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(4),
            &mut observer,
        )
        .await
        .unwrap();

        assert_eq!(observer.saved, [vec!["short".to_string()]]);
        assert_eq!(tool_contents(&conversation), ["short"]);
    }

    #[tokio::test]
    async fn an_observer_that_shortens_nothing_leaves_tool_results_whole() {
        let backend = ScriptedBackend::new(vec![
            response("", vec![named_call("search")]),
            response("done", vec![]),
        ]);
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SearchTool)];
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("go"));

        run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(4),
            &mut NoopToolLoopObserver,
        )
        .await
        .unwrap();

        assert_eq!(tool_contents(&conversation), ["search result"]);
    }

    fn named_call(name: &str) -> ToolCall {
        ToolCall {
            id: format!("id-{name}"),
            name: name.into(),
            args: json!({}),
        }
    }

    fn tool(
        name: &'static str,
        millis: u64,
        concurrency: ToolConcurrency,
        flight: &Arc<Flight>,
    ) -> Arc<dyn Tool> {
        Arc::new(SlowTool {
            name,
            delay: Duration::from_millis(millis),
            concurrency,
            flight: flight.clone(),
        })
    }

    /// Run one model turn calling `names`, then a final answer; the tool
    /// results in the conversation, in order, and the turn's wall time.
    async fn one_turn(
        tools: &[Arc<dyn Tool>],
        names: &[&str],
        observer: &mut BatchObserver,
    ) -> (Vec<(String, String)>, Duration) {
        let backend = ScriptedBackend::new(vec![
            response("", names.iter().map(|name| named_call(name)).collect()),
            response("done", vec![]),
        ]);
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("go"));
        let started = Instant::now();
        run_tool_loop(
            &backend,
            tools,
            &mut conversation,
            ToolLoopConfig::new(4),
            observer,
        )
        .await
        .unwrap();
        let elapsed = started.elapsed();
        let results = conversation
            .messages
            .iter()
            .filter(|message| message.role == ChatRole::Tool)
            .map(|message| {
                (
                    message.tool_call_id.clone().unwrap_or_default(),
                    message.content.clone(),
                )
            })
            .collect();
        (results, elapsed)
    }

    #[tokio::test]
    async fn shared_calls_run_together_and_answer_in_the_models_order() {
        use ToolConcurrency::Shared;
        let flight = Arc::new(Flight::default());
        let tools = vec![
            tool("slow", 300, Shared, &flight),
            tool("quick", 300, Shared, &flight),
        ];
        let mut observer = BatchObserver {
            concurrent: true,
            ..Default::default()
        };

        let (results, wall) = one_turn(&tools, &["slow", "quick"], &mut observer).await;

        assert_eq!(flight.max.load(std::sync::atomic::Ordering::SeqCst), 2);
        // Two 300 ms calls one after the other take 600 ms.
        assert!(wall < Duration::from_millis(550), "{wall:?}");
        let ids: Vec<_> = results.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["id-slow", "id-quick"]);
        assert!(results[0].1.contains("slow") && results[1].1.contains("quick"));
        assert!(
            observer
                .heard
                .iter()
                .all(|(_, elapsed)| *elapsed >= Duration::from_millis(300))
        );
    }

    #[tokio::test]
    async fn an_exclusive_call_runs_alone_between_shared_ones() {
        use ToolConcurrency::{Exclusive, Shared};
        let flight = Arc::new(Flight::default());
        let tools = vec![
            tool("read_a", 50, Shared, &flight),
            tool("read_b", 50, Shared, &flight),
            tool("edit", 50, Exclusive, &flight),
            tool("read_c", 50, Shared, &flight),
        ];
        let mut observer = BatchObserver {
            concurrent: true,
            ..Default::default()
        };

        let (results, _) = one_turn(
            &tools,
            &["read_a", "read_b", "edit", "read_c"],
            &mut observer,
        )
        .await;

        let started = flight.started.lock().unwrap().clone();
        let edit = started.iter().position(|name| name == "edit").unwrap();
        assert_eq!(
            edit, 2,
            "the edit starts after both earlier reads: {started:?}"
        );
        assert_eq!(started[3], "read_c");
        let heard: Vec<_> = observer
            .heard
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(&heard[2..], ["edit", "read_c"]);
        let ids: Vec<_> = results.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["id-read_a", "id-read_b", "id-edit", "id-read_c"]);
    }

    /// Shared for `{"read": true}`, exclusive otherwise, as the `agent`
    /// tool's kinds are (ADR-0024 Decision 1).
    struct ByArgs(Arc<Flight>);

    #[async_trait]
    impl Tool for ByArgs {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: "by_args".into(),
                description: "waits".into(),
                input_schema: json!({"type": "object"}),
                is_destructive: false,
            }
        }

        fn call_concurrency(&self, args: &serde_json::Value) -> ToolConcurrency {
            if args["read"] == json!(true) {
                ToolConcurrency::Shared
            } else {
                ToolConcurrency::Exclusive
            }
        }

        async fn call(&self, args: serde_json::Value) -> ToolResult {
            use std::sync::atomic::Ordering;
            let now = self.0.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.0.max.fetch_max(now, Ordering::SeqCst);
            self.0
                .started
                .lock()
                .unwrap()
                .push(args["name"].to_string());
            tokio::time::sleep(Duration::from_millis(100)).await;
            self.0.now.fetch_sub(1, Ordering::SeqCst);
            ToolResult::Text("done".into())
        }
    }

    #[tokio::test]
    async fn what_a_tool_spent_on_models_counts_in_the_loops_tokens() {
        // A tool that runs a model of its own, as an agent does.
        struct Spending(Arc<ToolSpend>);

        #[async_trait]
        impl Tool for Spending {
            fn def(&self) -> ToolDef {
                ToolDef {
                    name: "spend".into(),
                    description: String::new(),
                    input_schema: json!({"type": "object"}),
                    is_destructive: false,
                }
            }

            async fn call(&self, _args: serde_json::Value) -> ToolResult {
                self.0.add(100);
                ToolResult::Text("spent".into())
            }
        }

        #[derive(Default)]
        struct Usage(Vec<u64>);

        #[async_trait]
        impl ToolLoopObserver for Usage {
            async fn on_token_usage(&mut self, total: u64) {
                self.0.push(total);
            }
        }

        let spend = Arc::new(ToolSpend::default());
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(Spending(spend.clone()))];
        let call = ToolCall {
            id: "call_1".into(),
            name: "spend".into(),
            args: json!({}),
        };
        let backend =
            ScriptedBackend::new(vec![response("", vec![call]), response("done", vec![])]);
        let mut conversation = Conversation::new(None);
        conversation.messages.push(ChatMessage::user("go"));
        let mut observer = Usage::default();

        let outcome = run_tool_loop(
            &backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(4).with_tool_spend(spend.clone()),
            &mut observer,
        )
        .await
        .unwrap();

        assert_eq!(
            outcome.token_usage,
            1 + 100 + 1,
            "the two calls and the tool's"
        );
        assert_eq!(
            observer.0,
            vec![1, 101, 102],
            "reported once the tool's round ended"
        );
        assert_eq!(spend.take(), 0, "counted once");
    }

    #[tokio::test]
    async fn a_tool_runs_its_calls_together_or_alone_by_their_arguments() {
        let run = |reads: [bool; 2]| async move {
            let flight = Arc::new(Flight::default());
            let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(ByArgs(flight.clone()))];
            let calls = reads
                .iter()
                .enumerate()
                .map(|(index, read)| ToolCall {
                    id: format!("id-{index}"),
                    name: "by_args".into(),
                    args: json!({"read": read, "name": index}),
                })
                .collect();
            let backend = ScriptedBackend::new(vec![response("", calls), response("done", vec![])]);
            let mut conversation = Conversation::new(None);
            conversation.messages.push(ChatMessage::user("go"));
            let mut observer = BatchObserver {
                concurrent: true,
                ..Default::default()
            };
            run_tool_loop(
                &backend,
                &tools,
                &mut conversation,
                ToolLoopConfig::new(4),
                &mut observer,
            )
            .await
            .unwrap();
            flight.max.load(std::sync::atomic::Ordering::SeqCst)
        };

        assert_eq!(run([true, true]).await, 2, "two reading calls run together");
        assert_eq!(run([true, false]).await, 1, "a writing call runs alone");
        assert_eq!(run([false, false]).await, 1);
    }

    #[tokio::test]
    async fn an_observer_that_decides_alone_gets_one_call_at_a_time() {
        let flight = Arc::new(Flight::default());
        let tools = vec![
            tool("a", 20, ToolConcurrency::Shared, &flight),
            tool("b", 20, ToolConcurrency::Shared, &flight),
        ];
        let mut observer = BatchObserver::default();

        one_turn(&tools, &["a", "b"], &mut observer).await;

        assert_eq!(flight.max.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_refused_call_answers_after_the_calls_before_it_and_never_runs() {
        use ToolConcurrency::Shared;
        let flight = Arc::new(Flight::default());
        let tools = vec![
            tool("a", 50, Shared, &flight),
            tool("b", 10, Shared, &flight),
            tool("c", 10, Shared, &flight),
        ];
        let mut observer = BatchObserver {
            concurrent: true,
            refuse: Some("b"),
            ..Default::default()
        };

        let (results, _) = one_turn(&tools, &["a", "b", "c"], &mut observer).await;

        let ids: Vec<_> = results.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["id-a", "id-b", "id-c"]);
        assert!(results[1].1.contains("refused"));
        assert!(!flight.started.lock().unwrap().contains(&"b".to_string()));
        let refused = observer.heard.iter().find(|(name, _)| name == "b").unwrap();
        assert_eq!(refused.1, Duration::ZERO);
    }

    #[tokio::test]
    async fn a_turn_is_saveable_once_every_tool_call_answered() {
        let flight = Arc::new(Flight::default());
        let tools = vec![
            tool("a", 10, ToolConcurrency::Shared, &flight),
            tool("b", 10, ToolConcurrency::Exclusive, &flight),
        ];
        let mut observer = BatchObserver::default();

        let (results, _) = one_turn(&tools, &["a", "b"], &mut observer).await;

        assert_eq!(results.len(), 2);
        assert_eq!(
            observer.turns,
            [(ChatRole::Tool, 1)],
            "one completed turn, after both answers, the final reply not counted"
        );
    }
}
