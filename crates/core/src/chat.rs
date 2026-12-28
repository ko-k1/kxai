use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use koteli_shared::context::LlmCallTelemetry;
use koteli_shared::id::TaskId;
use tokio::sync::{mpsc, watch};

pub use crate::model::{
    ChatFailure, ChatResponse, ChatRetryStatus, ChatStreamDelta, LlmRequestContext,
};
use crate::tool::ToolResult;
use crate::tool::{
    AgentToolRuntime, ChatMessage, ToolCall, ToolDef, ToolOutputSink, ToolOutputStream,
};
use crate::tool_loop::{ToolDecision, ToolLoopConfig, ToolLoopObserver, run_tool_loop};

/// What a tool the user refused to allow returns, after its name; the
/// routed turn's reply recognises a refusal by it.
pub const NOT_ALLOWED: &str = "the user did not allow it";

pub const CHAT_EVENT_CHANNEL_CAPACITY: usize = 256;
pub const CHAT_STREAM_CHANNEL_CAPACITY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatStreamSaturated;

impl std::fmt::Display for ChatStreamSaturated {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("chat stream consumer could not keep up")
    }
}

impl std::error::Error for ChatStreamSaturated {}

pub fn try_send_stream_delta(
    sender: &mpsc::Sender<ChatStreamDelta>,
    delta: ChatStreamDelta,
) -> Result<(), ChatStreamSaturated> {
    match sender.try_send(delta) {
        Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => Ok(()),
        Err(mpsc::error::TrySendError::Full(_)) => Err(ChatStreamSaturated),
    }
}

#[derive(Debug)]
pub enum ConfirmationAction {
    AllowOnce,
    AllowSession,
    AllowDir,
    AskAgent(String),
    Deny,
}

/// How often a chat turn runs one tool with equal arguments in a row, or
/// while it learns nothing new (I-103 S12d); each further call is refused,
/// unrun (I-087 S5, D9), and after [`MAX_REFUSED_REPEATS`] replies of such
/// calls the turn's next call is its last (I-100 S2). I-098 A5 dropped the
/// stop after five failed rounds, which ended parity runs with no answer.
pub const MAX_IDENTICAL_TOOL_CALLS: u32 = 2;

/// Replies in a row holding only calls refused as repeats after which a
/// turn's next model call is its last, asking for text (I-100 S2).
pub const MAX_REFUSED_REPEATS: u32 = 3;

#[derive(Debug, Clone)]
pub struct ChatConfig {
    pub allow_destructive: bool,
    pub max_turns: u32,
    pub max_turn_continuations: u32,
    pub context_window: Option<u64>,
    /// Whether a client that keeps local history compacts it automatically.
    /// The tool loop never compacts; it only reports pressure.
    pub auto_compact: bool,
    /// Context-window fill percentage at which a turn emits
    /// [`ChatEvent::ContextWarning`]; clients compact on it.
    pub auto_compact_threshold: u8,
    pub system_prompt: String,
    /// The thinking level every model call of the turn asks for (I-043).
    pub reasoning_effort: Option<koteli_shared::reasoning::ReasoningEffort>,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            allow_destructive: false,
            max_turns: 50,
            max_turn_continuations: 4,
            context_window: None,
            auto_compact: true,
            auto_compact_threshold: crate::tool_loop::DEFAULT_CONTEXT_WARNING_PERCENT,
            system_prompt: "\
You are koteli, a helpful AI assistant integrated with a work tool. \
Use only the tools exposed in the current session, and do not claim capabilities that are absent. \
Always explain what you are doing. \
When you use a tool, wait for its result before responding to the user."
                .into(),
            reasoning_effort: None,
        }
    }
}

#[derive(Debug)]
pub enum ChatEvent {
    Retry(ChatRetryStatus),
    Token(String),
    ThoughtDelta(String),
    ThoughtCompleted {
        text: String,
        duration: Duration,
    },
    ToolCallMade {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    ToolSuccess {
        id: String,
        output: String,
    },
    /// A running tool's output as it is written.
    ///
    /// WHY display-only: a client shows it under the running call to prove
    /// the command is alive; it never enters the conversation, the model's
    /// context, or the token count. `text` is the newest bounded tail and
    /// `total_lines` counts everything seen, so a folded view can say how much
    /// is hidden. The final [`ChatEvent::ToolSuccess`] remains authoritative.
    ToolOutput {
        id: String,
        text: String,
        total_lines: u64,
    },
    ToolError {
        id: String,
        name: String,
        error: String,
    },
    /// A delegated sub-agent reported progress while its tool call runs.
    ///
    /// WHY: `run_coding_task` waits up to ten minutes for the task pipeline.
    /// Without a step between `ToolCallMade` and the result, the conversation
    /// looks hung. Progress is display-only: it never enters the conversation
    /// history, so it costs no context and cannot inject prompts into the turn.
    ToolProgress {
        task_id: TaskId,
        text: String,
        /// The tool call the line belongs to; `None` from a sender that
        /// does not know it, shown under the latest running call.
        call_id: Option<String>,
    },
    ConfirmRequest {
        id: String,
        name: String,
        details: String,
        response: tokio::sync::oneshot::Sender<ConfirmationAction>,
    },
    TokenUsage(u64),
    LlmCallCompleted(LlmCallTelemetry),
    ContextWarning {
        estimated_tokens: u64,
        percent: u8,
    },
    Done,
    Error(ChatFailure),
    /// A prompt this turn raised was settled by someone else: another client
    /// attached to the same daemon turn, automation, or its expiry (`by` is
    /// `None`). Raised only by a client relaying a daemon turn.
    PromptResolved {
        id: String,
        name: String,
        /// The answer; `None` when nobody answered in time.
        answer: Option<ConfirmationAction>,
        by: Option<String>,
    },
    /// The messages that started a turn this client follows, and the client
    /// that sent them (`client-<n>`, `http`, or a client token's name;
    /// ADR-0016 Decision 5). Raised only by a client relaying a daemon turn
    /// it asked to be told about.
    UserMessage {
        messages: Vec<ChatMessage>,
        by: String,
    },
    /// A message sent into the running turn joined it here, before the
    /// model call that reads it: `id` is the one its sender named it by,
    /// `by` who sent it, as in [`ChatEvent::UserMessage`].
    MessageJoined {
        id: String,
        messages: Vec<ChatMessage>,
        by: String,
    },
}

/// Longest live tail kept for the transcript.
///
/// WHY bounded: the final `ToolSuccess` carries the complete result, so the
/// live view only needs enough text to show what is moving.
const TOOL_LIVE_TAIL_BYTES: usize = 64 * 1024;

/// Shortest gap between two live snapshots of one call.
///
/// WHY coalesced: a verbose build writes thousands of small chunks; one event
/// per chunk would flood the session's bounded replay and redraw budget.
const TOOL_LIVE_EMIT_INTERVAL: Duration = Duration::from_millis(200);

/// A running tool's output, kept as a bounded tail and sent as snapshots.
///
/// The sink never blocks: a full event channel drops the snapshot, and the
/// next tick or the finish flush sends the newest tail again.
struct ChatToolOutputSink {
    events: mpsc::Sender<ChatEvent>,
    call_id: String,
    state: Mutex<ChatLiveOutput>,
}

struct ChatLiveOutput {
    tail: String,
    /// Bytes of an unfinished UTF-8 character, one buffer per stream so a
    /// stderr chunk cannot corrupt a split stdout character (or the reverse).
    pending_stdout: Vec<u8>,
    pending_stderr: Vec<u8>,
    newlines: u64,
    dirty: bool,
    last_emit: Instant,
}

impl ChatToolOutputSink {
    fn new(events: mpsc::Sender<ChatEvent>, call_id: String) -> Self {
        Self {
            events,
            call_id,
            state: Mutex::new(ChatLiveOutput {
                tail: String::new(),
                pending_stdout: Vec::new(),
                pending_stderr: Vec::new(),
                newlines: 0,
                dirty: false,
                // The first chunk reaches the screen at once; later chunks
                // coalesce.
                last_emit: Instant::now() - TOOL_LIVE_EMIT_INTERVAL,
            }),
        }
    }

    fn append(&self, state: &mut ChatLiveOutput, text: &str) {
        state.newlines +=
            u64::try_from(text.bytes().filter(|byte| *byte == b'\n').count()).unwrap_or(u64::MAX);
        state.tail.push_str(text);
        if state.tail.len() > TOOL_LIVE_TAIL_BYTES {
            let mut cut = state.tail.len() - TOOL_LIVE_TAIL_BYTES;
            while !state.tail.is_char_boundary(cut) {
                cut += 1;
            }
            // Start on a whole line when there is one in reach, so the first
            // preview row is not the middle of an old line. Keep the tail
            // non-empty: when the overflow is one long line whose only
            // newline is its last byte, draining through it would leave
            // nothing to show while the command keeps running.
            if let Some(newline) = state.tail[cut..].find('\n') {
                let next_line = cut + newline + 1;
                if next_line < state.tail.len() {
                    cut = next_line;
                }
            }
            state.tail.drain(..cut);
        }
        state.dirty = true;
    }

    fn emit(&self, state: &mut ChatLiveOutput, force: bool) {
        if !state.dirty || (!force && state.last_emit.elapsed() < TOOL_LIVE_EMIT_INTERVAL) {
            return;
        }
        let total_lines = state.newlines.saturating_add(u64::from(
            !state.tail.is_empty() && !state.tail.ends_with('\n'),
        ));
        let event = ChatEvent::ToolOutput {
            id: self.call_id.clone(),
            text: state.tail.clone(),
            total_lines,
        };
        if self.events.try_send(event).is_ok() {
            state.dirty = false;
            state.last_emit = Instant::now();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ChatLiveOutput> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl ToolOutputSink for ChatToolOutputSink {
    fn output(&self, stream: ToolOutputStream, bytes: &[u8]) {
        let mut state = self.lock();
        let pending = match stream {
            ToolOutputStream::Stdout => &mut state.pending_stdout,
            ToolOutputStream::Stderr => &mut state.pending_stderr,
        };
        pending.extend_from_slice(bytes);
        let text = drain_complete_utf8(pending);
        if !text.is_empty() {
            self.append(&mut state, &text);
        }
        self.emit(&mut state, false);
    }

    fn tick(&self) {
        let mut state = self.lock();
        self.emit(&mut state, false);
    }

    fn finish(&self) {
        let mut state = self.lock();
        self.emit(&mut state, true);
    }
}

/// Take the complete UTF-8 prefix out of `pending`, keeping an incomplete
/// character for the next chunk. Invalid bytes become replacement glyphs.
fn drain_complete_utf8(pending: &mut Vec<u8>) -> String {
    let mut text = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                text.push_str(valid);
                pending.clear();
                return text;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    if let Ok(prefix) = std::str::from_utf8(&pending[..valid]) {
                        text.push_str(prefix);
                    }
                    pending.drain(..valid);
                }
                match error.error_len() {
                    Some(len) => {
                        pending.drain(..len.min(pending.len()));
                        text.push('\u{FFFD}');
                    }
                    None => return text,
                }
            }
        }
    }
}

#[async_trait]
pub trait ChatBackend: Send + Sync {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure>;

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        _request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        self.chat(messages, system_prompt, tools).await
    }

    async fn chat_with_context_stream(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
        stream_tx: mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        let response = self
            .chat_with_context(messages, system_prompt, tools, request_context)
            .await?;
        if !response.reasoning.is_empty() {
            let _ = stream_tx
                .send(ChatStreamDelta::reasoning(response.reasoning.clone()))
                .await;
        }
        Ok(response)
    }
}

/// `backend`'s whole answer, asked for as a stream that nobody watches.
///
/// WHY a stream: a server that is asked for an answer in one piece says
/// nothing until the last word is written, so a slow one looks dead however
/// well it works, and the wait for its first byte ends the request (T-520).
pub async fn whole_answer(
    backend: &dyn ChatBackend,
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
    tools: &[ToolDef],
    request_context: &LlmRequestContext,
) -> Result<ChatResponse, ChatFailure> {
    let (stream_tx, mut stream_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
    let answer = backend.chat_with_context_stream(
        messages,
        system_prompt,
        tools,
        request_context,
        stream_tx,
    );
    // INVARIANT: read while it is written; a full channel would hold the
    // answer back for good.
    let unwatched = async { while stream_rx.recv().await.is_some() {} };
    let (answer, ()) = tokio::join!(answer, unwatched);
    answer
}

pub struct Conversation {
    pub system_prompt: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub request_context: LlmRequestContext,
}

impl Conversation {
    pub fn new(system_prompt: Option<String>) -> Self {
        Self {
            system_prompt,
            messages: Vec::new(),
            request_context: LlmRequestContext::default(),
        }
    }
}

/// How long a turn waits before resuming after its model call failed with
/// the provider unavailable, per consecutive failure without progress.
///
/// WHY at the turn: the provider client has already retried for about a
/// minute, and a failed turn rolls back. Once a delegation of the turn has
/// merged it cannot be retried at all, so its report would be lost. Resuming
/// keeps the transaction and every completed tool result, and asks the model
/// again from there (as pi resumes its agent after a retryable error). The
/// count resets once a model call succeeds, so a long turn is not charged
/// for an earlier outage.
pub const PROVIDER_COOLDOWNS: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(60),
];

/// The reason a turn stopped by [`TurnStop::request`] fails with. Clients
/// read "chat session interrupted" as a stop, not a provider failure.
pub const STOPPED_REASON: &str = "chat session interrupted";

/// What a turn that stopped or failed after completed tool calls adds to
/// its failure: its work is on disk and in the conversation (I-092, D33).
pub const KEPT_NOTE: &str = "What this turn changed is kept; say \"go on\" to continue.";

/// Asks a running turn to stop (I-092, D33): the turn ends at once,
/// dropping the model call or tool call it waits on, keeps its completed
/// tool calls, and commits their writes, where aborting its task would lose
/// them. Cloned freely; asking twice is asking once.
#[derive(Clone, Debug)]
pub struct TurnStop(Arc<watch::Sender<bool>>);

impl TurnStop {
    /// Ask the turn to stop: the running one, or the next to start. A turn
    /// clears the request as it ends, so a stop never outlives its turn.
    pub fn request(&self) {
        self.0.send_replace(true);
    }
}

/// What a running turn has done so far, for a side question asked while it
/// runs (I-094, ADR-0022 Decision 1): its request, then every tool batch it
/// completed, as the turn holds them; empty when no turn runs.
///
/// WHY a shared copy: a turn's messages live in its own loop until it ends,
/// and its session's record holds only the conversation before it.
#[derive(Debug, Clone, Default)]
pub struct TurnProgress(Arc<std::sync::Mutex<Vec<ChatMessage>>>);

impl TurnProgress {
    /// The running turn's messages so far; empty when none runs.
    pub fn snapshot(&self) -> Vec<ChatMessage> {
        self.lock().clone()
    }

    fn set(&self, messages: Vec<ChatMessage>) {
        *self.lock() = messages;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<ChatMessage>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A message a human sent into a running turn: the request and its
/// attachments as the client prepared them, the id the client named it by,
/// and who sent it.
#[derive(Debug, Clone)]
pub struct SteeredMessage {
    pub id: String,
    pub messages: Vec<ChatMessage>,
    pub by: String,
}

/// Messages sent into a running turn (steering): each joins the turn before
/// its next model call, or after its answer, which then goes on to answer
/// it. Open only while a turn runs, so a message is either joined or given
/// back, never left with no turn to take it.
///
/// WHY a shared handle: the turn runs in its own loop, and the message
/// arrives on another connection while it does.
#[derive(Debug, Clone, Default)]
pub struct TurnInbox(Arc<std::sync::Mutex<Inbox>>);

#[derive(Debug, Default)]
struct Inbox {
    open: bool,
    waiting: Vec<SteeredMessage>,
}

impl TurnInbox {
    /// Hand `message` to the running turn. Given back when no turn runs, or
    /// the running one has answered and is ending.
    pub fn push(&self, message: SteeredMessage) -> Result<(), SteeredMessage> {
        let mut inbox = self.lock();
        if !inbox.open {
            return Err(message);
        }
        inbox.waiting.push(message);
        Ok(())
    }

    fn open(&self) {
        let mut inbox = self.lock();
        inbox.open = true;
        inbox.waiting.clear();
    }

    fn take(&self) -> Vec<SteeredMessage> {
        std::mem::take(&mut self.lock().waiting)
    }

    /// After an answer: what waits, or, with nothing waiting, close.
    /// INVARIANT: one lock for both, so a message pushed meanwhile either
    /// joins or is refused.
    fn take_or_close(&self) -> Vec<SteeredMessage> {
        let mut inbox = self.lock();
        if inbox.waiting.is_empty() {
            inbox.open = false;
        }
        std::mem::take(&mut inbox.waiting)
    }

    /// The turn ended: refuse from now on, and give back what never joined.
    fn close(&self) -> Vec<SteeredMessage> {
        let mut inbox = self.lock();
        inbox.open = false;
        std::mem::take(&mut inbox.waiting)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inbox> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub struct ConversationalAgent {
    backend: Arc<dyn ChatBackend>,
    tool_runtime: AgentToolRuntime,
    pub config: ChatConfig,
    pub conversation: Conversation,
    pub token_usage: u64,
    failed_turn: Option<FailedTurn>,
    provider_cooldowns: Vec<Duration>,
    stop: Arc<watch::Sender<bool>>,
    /// Whether the last turn ended because a [`TurnStop`] asked it to.
    stopped: bool,
    progress: TurnProgress,
    inbox: TurnInbox,
    /// What the turn's tools spent on models of their own, counted in the
    /// turn's usage (I-091 S6).
    tool_spend: Option<Arc<crate::tool_loop::ToolSpend>>,
}

#[derive(Debug, Clone)]
pub struct FailedTurn {
    pub prepared: Vec<ChatMessage>,
    pub turn_start: usize,
    pub checkpoint_len: usize,
    pub retry_allowed: bool,
}

impl FailedTurn {
    pub fn prepared(messages: Vec<ChatMessage>, turn_start: usize) -> Self {
        Self {
            prepared: messages,
            turn_start,
            checkpoint_len: turn_start,
            retry_allowed: true,
        }
    }

    pub fn checkpoint(turn_start: usize, checkpoint_len: usize) -> Self {
        Self {
            prepared: Vec::new(),
            turn_start,
            checkpoint_len,
            retry_allowed: true,
        }
    }
}

impl ConversationalAgent {
    pub fn new(
        backend: Arc<dyn ChatBackend>,
        tools: Vec<Arc<dyn crate::tool::Tool>>,
        config: ChatConfig,
    ) -> Self {
        Self::with_runtime(backend, tools.into(), config)
    }

    pub fn with_runtime(
        backend: Arc<dyn ChatBackend>,
        tool_runtime: AgentToolRuntime,
        config: ChatConfig,
    ) -> Self {
        let system_prompt = Some(config.system_prompt.clone());
        let context_window = config.context_window;
        let reasoning_effort = config.reasoning_effort;
        Self {
            backend,
            tool_runtime,
            config,
            conversation: Conversation {
                request_context: LlmRequestContext {
                    purpose: "chat".into(),
                    context_window,
                    // WHY here: the tool loop reuses this context for every
                    // call of the turn, continuations included.
                    reasoning_effort,
                    ..LlmRequestContext::default()
                },
                ..Conversation::new(system_prompt)
            },
            token_usage: 0,
            failed_turn: None,
            provider_cooldowns: PROVIDER_COOLDOWNS.to_vec(),
            stop: Arc::new(watch::channel(false).0),
            stopped: false,
            progress: TurnProgress::default(),
            inbox: TurnInbox::default(),
            tool_spend: None,
        }
    }

    /// Count what the turn's tools add to `spend`, such as its agents'
    /// model calls, in the turn's token usage.
    pub fn with_tool_spend(mut self, spend: Arc<crate::tool_loop::ToolSpend>) -> Self {
        self.tool_spend = Some(spend);
        self
    }

    /// A handle that stops this agent's running turn (I-092, D33).
    pub fn stop_handle(&self) -> TurnStop {
        TurnStop(self.stop.clone())
    }

    /// A handle that reads what this agent's running turn did so far (I-094).
    pub fn progress_handle(&self) -> TurnProgress {
        self.progress.clone()
    }

    /// A handle that sends messages into this agent's running turn.
    pub fn inbox_handle(&self) -> TurnInbox {
        self.inbox.clone()
    }

    /// Whether the last turn ended because its [`TurnStop`] asked it to.
    pub fn was_stopped(&self) -> bool {
        self.stopped
    }

    /// Wait `cooldowns` instead of [`PROVIDER_COOLDOWNS`]; empty fails a
    /// turn on the first unavailable-provider error.
    pub fn with_provider_cooldowns(mut self, cooldowns: Vec<Duration>) -> Self {
        self.provider_cooldowns = cooldowns;
        self
    }

    pub fn failed_turn(&self) -> Option<&FailedTurn> {
        self.failed_turn.as_ref()
    }

    pub fn take_failed_turn(&mut self) -> Option<FailedTurn> {
        self.failed_turn.take()
    }

    pub fn restore_failed_turn(&mut self, failed_turn: FailedTurn) {
        self.failed_turn = Some(failed_turn);
    }

    pub fn mark_retry_uncertain(&mut self) {
        if let Some(failed) = &mut self.failed_turn {
            failed.retry_allowed = false;
        }
    }

    pub async fn process_turn(
        &mut self,
        user_input: String,
        events: mpsc::Sender<ChatEvent>,
    ) -> Result<(), ChatFailure> {
        self.process_prepared_turn(vec![ChatMessage::user(&user_input)], events)
            .await
    }

    pub async fn process_prepared_turn(
        &mut self,
        prepared: Vec<ChatMessage>,
        events: mpsc::Sender<ChatEvent>,
    ) -> Result<(), ChatFailure> {
        let turn_start = self.conversation.messages.len();
        self.conversation.messages.extend(prepared.clone());
        self.failed_turn = None;
        self.process_transaction(turn_start, prepared, events).await
    }

    pub async fn process_existing_turn(
        &mut self,
        events: mpsc::Sender<ChatEvent>,
    ) -> Result<(), ChatFailure> {
        let turn_start = active_turn_start(&self.conversation.messages);
        let prepared = self.conversation.messages[turn_start..].to_vec();
        self.failed_turn = None;
        self.process_transaction(turn_start, prepared, events).await
    }

    pub async fn retry_failed_turn(
        &mut self,
        events: mpsc::Sender<ChatEvent>,
    ) -> Result<(), ChatFailure> {
        let failed = self
            .failed_turn
            .take()
            .ok_or_else(|| ChatFailure::invalid("nothing to retry"))?;
        if !failed.retry_allowed {
            self.failed_turn = Some(failed);
            return Err(ChatFailure::invalid(
                "retry disabled because an interrupted tool may have produced side effects",
            ));
        }
        let prepared = if failed.checkpoint_len == failed.turn_start {
            self.conversation.messages.extend(failed.prepared.clone());
            failed.prepared
        } else if failed.prepared.is_empty() {
            // A checkpoint with no prepared copy (the prompt lives only in
            // history): carry the tail so a failure that rolls back to
            // `turn_start` still has the prompt to offer for retry.
            self.conversation
                .messages
                .get(failed.turn_start..failed.checkpoint_len)
                .map(<[ChatMessage]>::to_vec)
                .unwrap_or_default()
        } else {
            failed.prepared
        };
        self.process_transaction(failed.turn_start, prepared, events)
            .await
    }

    async fn process_transaction(
        &mut self,
        turn_start: usize,
        prepared: Vec<ChatMessage>,
        events: mpsc::Sender<ChatEvent>,
    ) -> Result<(), ChatFailure> {
        self.stopped = false;
        self.progress.set(prepared.clone());
        self.inbox.open();
        let result = self.run_transaction(turn_start, prepared, events).await;
        // WHY told, not kept: its sender still holds each one and sends it
        // as the next turn; the ending turn never read it.
        let unjoined = self.inbox.close();
        if !unjoined.is_empty() {
            tracing::info!(
                count = unjoined.len(),
                "messages sent into the turn as it ended did not join it"
            );
        }
        // WHY emptied as the turn ends: the session's record holds the turn
        // from now on, and a side question must not read it twice.
        self.progress.set(Vec::new());
        // WHY cleared as the turn ends, not as it starts: a stop asked while
        // the turn was being prepared is this turn's, and one this turn
        // answered is not the next's.
        self.stop.send_replace(false);
        result
    }

    async fn run_transaction(
        &mut self,
        turn_start: usize,
        prepared: Vec<ChatMessage>,
        events: mpsc::Sender<ChatEvent>,
    ) -> Result<(), ChatFailure> {
        let mut stop = self.stop.subscribe();
        if let Some(transaction) = self.tool_runtime.transaction()
            && let Err(error) = transaction.begin().await
        {
            self.conversation.messages.truncate(turn_start);
            self.failed_turn = Some(FailedTurn::prepared(prepared, turn_start));
            return Err(ChatFailure::invalid(format!(
                "failed to begin tool transaction: {error}"
            )));
        }
        let mut observer = ChatLoopObserver {
            progress: self.progress.clone(),
            turn_start,
            events: events.clone(),
            allow_destructive: self.config.allow_destructive,
            starting_token_usage: self.token_usage,
            model_turn_started_at: None,
            model_turn: None,
            emit_tokens: true,
            content_was_streamed: false,
            streamed_reasoning: String::new(),
            thought_completed: false,
            run_tokens: 0,
            inbox: self.inbox.clone(),
            joined: Vec::new(),
        };
        let turn_mark = self.conversation.messages.len();
        let mut stalls = 0;
        let mut resumed = false;
        let mut spent_before_resume = 0u64;
        let result = loop {
            let progress_mark = self.conversation.messages.len();
            let mut config = ToolLoopConfig::new(self.config.max_turns)
                .with_max_continuations(self.config.max_turn_continuations)
                .with_context_warning_percent(self.config.auto_compact_threshold)
                .with_context_fit(self.config.auto_compact_threshold)
                .with_max_identical_calls(MAX_IDENTICAL_TOOL_CALLS);
            let limit = self
                .config
                .max_turns
                .saturating_mul(self.config.max_turn_continuations.saturating_add(1));
            config.max_turn_message = turn_limit_message(limit);
            config = config
                .with_final_answer(final_answer_prompt(limit))
                .with_repeat_stop(
                    MAX_REFUSED_REPEATS,
                    repeat_answer_prompt(MAX_REFUSED_REPEATS),
                    repeat_stop_message(MAX_REFUSED_REPEATS),
                );
            if resumed {
                config = config.resumed();
            }
            if let Some(spend) = &self.tool_spend {
                config = config.with_tool_spend(spend.clone());
            }
            // WHY dropped at its await: the model call or tool call the
            // loop waits on ends with it, as the abort did, but the turn goes
            // on to keep what it completed (I-092, D33).
            // WHY biased: a stop asked wins over a loop ready to go on.
            let result = tokio::select! {
                biased;
                () = stop_requested(&mut stop) => {
                    self.stopped = true;
                    Err(ChatFailure::invalid(STOPPED_REASON))
                }
                result = run_tool_loop(
                    self.backend.as_ref(),
                    self.tool_runtime.tools(),
                    &mut self.conversation,
                    config,
                    &mut observer,
                ) => result,
            };
            let failure = match result {
                Err(failure) if self.stopped => break Err(failure),
                Err(failure) if failure.error.is_provider_unavailable() => failure,
                other => break other,
            };
            // WHY progress resets the count: a model call succeeded since
            // the last outage (pi counts the same way).
            if self.conversation.messages.len() > progress_mark {
                stalls = 0;
            }
            // WHY no wait: the cooldowns protect a turn's work, and this one
            // has none yet, while its user waits to learn that the model
            // server is not running. Sending the message again costs nothing
            // (I-105 S2). A busy server is still waited for.
            if self.conversation.messages.len() == turn_mark
                && failure.error.provider_kind() == koteli_shared::error::ProviderErrorKind::Network
            {
                break Err(failure);
            }
            let Some(&delay) = self.provider_cooldowns.get(stalls) else {
                break Err(failure);
            };
            stalls += 1;
            tracing::warn!(
                error = %failure.error,
                wait_ms = delay.as_millis() as u64,
                "chat model provider unavailable; resuming the turn after a cooldown"
            );
            observer
                .on_retry(&ChatRetryStatus {
                    attempt: stalls + 1,
                    max_attempts: self.provider_cooldowns.len() + 1,
                    delay_ms: delay.as_millis().try_into().unwrap_or(u64::MAX),
                    kind: failure.error.provider_kind(),
                    message: "model provider unavailable; resuming the turn".into(),
                    reset_partial: true,
                })
                .await;
            // WHY carried: a failed run returns no outcome, so the tokens
            // its successful model calls spent would otherwise go uncounted.
            spent_before_resume = spent_before_resume.saturating_add(observer.run_tokens);
            observer.starting_token_usage = observer
                .starting_token_usage
                .saturating_add(observer.run_tokens);
            observer.run_tokens = 0;
            tokio::select! {
                biased;
                () = stop_requested(&mut stop) => {
                    self.stopped = true;
                    break Err(ChatFailure::invalid(STOPPED_REASON));
                }
                () = tokio::time::sleep(delay) => {}
            }
            resumed = true;
        };
        self.config.allow_destructive = observer.allow_destructive;
        // WHY with the request: a turn rolled back takes its joined messages
        // with it, and its retry must replay them, not lose them.
        let mut prepared = prepared;
        prepared.append(&mut observer.joined);
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(failure) => {
                return Err(self.keep_stopped_turn(turn_start, prepared, failure).await);
            }
        };
        // WHY a turn at the turn limit commits like any other (I-087 S5,
        // D10): its writes were each allowed, and live a correct, checked fix
        // was rolled back with the turn; the limit's message says it stopped.
        if let Some(transaction) = self.tool_runtime.transaction()
            && let Err(error) = transaction.commit().await
        {
            if let Err(rollback_error) = transaction.rollback().await {
                tracing::error!(
                    "tool transaction commit failed ({error}); rollback also failed: {rollback_error}"
                );
            }
            self.conversation.messages.truncate(turn_start);
            self.failed_turn = Some(FailedTurn::prepared(prepared, turn_start));
            return Err(ChatFailure::invalid(format!(
                "failed to commit tool transaction: {error}"
            )));
        }
        self.failed_turn = None;
        self.token_usage = self
            .token_usage
            .saturating_add(spent_before_resume)
            .saturating_add(outcome.token_usage);
        let _ = events.send(ChatEvent::Done).await;
        Ok(())
    }
}

impl ConversationalAgent {
    /// End a turn that stopped or failed (I-092, D33): with a completed tool
    /// call, keep the prompt and every completed tool batch in the
    /// conversation, commit the staged writes, and say so in the failure, so
    /// "go on" continues from what is on disk; with none, roll back and
    /// offer the prompt for retry, as before.
    async fn keep_stopped_turn(
        &mut self,
        turn_start: usize,
        prepared: Vec<ChatMessage>,
        failure: ChatFailure,
    ) -> ChatFailure {
        self.close_stopped_calls(turn_start).await;
        let kept = turn_start + completed_prefix(&self.conversation.messages[turn_start..]);
        let has_work = self.conversation.messages[turn_start..kept]
            .iter()
            .any(|message| !message.tool_calls.is_empty());
        if has_work {
            let committed = match self.tool_runtime.transaction() {
                Some(transaction) => match transaction.commit().await {
                    Ok(()) => true,
                    Err(error) => {
                        tracing::error!(
                            "a stopped turn's tool transaction did not commit: {error}"
                        );
                        if let Err(error) = transaction.rollback().await {
                            tracing::error!("failed to roll back tool transaction: {error}");
                        }
                        false
                    }
                },
                None => true,
            };
            if committed {
                // WHY trimmed to the completed prefix: a call without its
                // result is a request no provider accepts next.
                self.conversation.messages.truncate(kept);
                self.failed_turn = Some(FailedTurn::checkpoint(turn_start, kept));
                return with_kept_note(failure);
            }
        } else if let Some(transaction) = self.tool_runtime.transaction()
            && let Err(error) = transaction.rollback().await
        {
            tracing::error!("failed to roll back tool transaction: {error}");
        }
        self.conversation.messages.truncate(turn_start);
        self.failed_turn = Some(FailedTurn {
            prepared,
            turn_start,
            checkpoint_len: turn_start,
            retry_allowed: true,
        });
        failure
    }
}

/// Resolve once `stop` asks the turn to stop; never, if its sender is gone.
async fn stop_requested(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|stopped| *stopped).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// How many of a turn's messages form its completed prefix: the longest one
/// in which every tool call has its result.
fn completed_prefix(messages: &[ChatMessage]) -> usize {
    let mut open: Vec<&str> = Vec::new();
    let mut kept = 0;
    for (index, message) in messages.iter().enumerate() {
        open.extend(message.tool_calls.iter().map(|call| call.id.as_str()));
        if message.role == crate::tool::ChatRole::Tool
            && let Some(id) = message.tool_call_id.as_deref()
        {
            open.retain(|open_id| *open_id != id);
        }
        if open.is_empty() {
            kept = index + 1;
        }
    }
    kept
}

impl ConversationalAgent {
    /// Give the calls the turn stopped waiting on a result, when one of
    /// them left staged work to keep ([`Tool::stopped_result`]): that
    /// call's own, and for the others that they did not finish. With none,
    /// the batch stays open and is left out, as before.
    ///
    /// WHY: the stopped turn commits only what completed calls did, and
    /// without a result the work of an `agent` call whose agents wrote was
    /// rolled back (I-091 S5).
    async fn close_stopped_calls(&mut self, turn_start: usize) {
        let messages = &self.conversation.messages;
        let done = turn_start + completed_prefix(&messages[turn_start..]);
        let Some(batch) = messages
            .get(done)
            .filter(|message| !message.tool_calls.is_empty())
        else {
            return;
        };
        let answered: Vec<&str> = messages[done + 1..]
            .iter()
            .filter(|message| message.role == crate::tool::ChatRole::Tool)
            .filter_map(|message| message.tool_call_id.as_deref())
            .collect();
        let open: Vec<ToolCall> = batch
            .tool_calls
            .iter()
            .filter(|call| !answered.contains(&call.id.as_str()))
            .cloned()
            .collect();
        let mut closed = Vec::with_capacity(open.len());
        for call in open {
            let tool = self
                .tool_runtime
                .tools()
                .iter()
                .find(|tool| tool.def().name == call.name)
                .cloned();
            let result = match &tool {
                Some(tool) => tool.stopped_result(&call).await,
                None => None,
            };
            closed.push((call, tool, result));
        }
        if closed.iter().all(|(_, _, result)| result.is_none()) {
            return;
        }
        for (call, tool, result) in closed {
            let result = result.unwrap_or_else(|| {
                ToolResult::Error(format!("{} did not finish: the turn stopped", call.name))
            });
            let message = match tool {
                Some(tool) => tool.result_message(&call, &result),
                None => ChatMessage::tool(&call.id, crate::tool_loop::tool_result_message(&result)),
            };
            self.conversation.messages.push(message);
        }
    }
}

/// `failure` with [`KEPT_NOTE`] after its text, where it has text; its kind
/// is unchanged, as clients classify by it.
fn with_kept_note(mut failure: ChatFailure) -> ChatFailure {
    match &mut failure.error {
        koteli_shared::error::LLMError::InvalidResponse { reason } => {
            *reason = format!("{reason}: {KEPT_NOTE}");
        }
        koteli_shared::error::LLMError::ProviderError(details) => {
            // WHY a sentence of its own: the message ends the error's line
            // with the provider's words.
            let said = details.message.trim_end_matches('.');
            details.message = format!("{said}. {KEPT_NOTE}");
        }
        _ => {}
    }
    failure
}

/// The answer of a chat turn stopped by its turn limit of `limit` model
/// turns: what happened to its work, and how to go on.
/// What a turn's last allowed model call is told (I-100 S1).
fn final_answer_prompt(limit: u32) -> String {
    format!(
        "This turn has reached its limit of {limit} model calls, so this is its last reply \
         and no tool will run. Answer the user now, in text, from what the turn found: what \
         you did, what you found, and what is left undone."
    )
}

/// What a turn's last call is told when refused repeats brought it
/// forward (I-100 S2). WHY "was refused": the stop comes at the last
/// refusal, before any call after it (S4).
fn repeat_answer_prompt(refused: u32) -> String {
    format!(
        "This turn's tool calls were refused {refused} times in a row as repeats, so this is \
         its last reply and no tool will run. Answer the user now, in text, from what the \
         turn found: what you did, what you found, and what is left undone."
    )
}

fn repeat_stop_message(refused: u32) -> String {
    format!(
        "Stopped: this turn kept repeating tool calls, refused {refused} times in a row. \
         What it changed is kept; say \"go on\" to continue."
    )
}

fn turn_limit_message(limit: u32) -> String {
    format!(
        "Stopped: this turn reached its limit of {limit} model turns. What it changed is \
         kept; say \"go on\" to continue."
    )
}

fn active_turn_start(messages: &[ChatMessage]) -> usize {
    messages
        .iter()
        .rposition(|message| {
            message.role == crate::tool::ChatRole::Assistant && message.tool_calls.is_empty()
        })
        .map_or(0, |index| index + 1)
}

struct ChatLoopObserver {
    /// Where the turn's completed batches are shared, from `turn_start` on.
    progress: TurnProgress,
    turn_start: usize,
    events: mpsc::Sender<ChatEvent>,
    allow_destructive: bool,
    starting_token_usage: u64,
    model_turn_started_at: Option<Instant>,
    /// The current model turn and when it started, for the timing log.
    ///
    /// WHY apart from `model_turn_started_at`: that one is taken when the
    /// turn's thought completes, which may be before the response ends.
    model_turn: Option<(u32, Instant)>,
    emit_tokens: bool,
    content_was_streamed: bool,
    streamed_reasoning: String,
    thought_completed: bool,
    /// Tokens the current tool-loop run reported so far.
    run_tokens: u64,
    inbox: TurnInbox,
    /// Every message that joined the turn, in order.
    joined: Vec<ChatMessage>,
}

impl ChatLoopObserver {
    async fn complete_thought(&mut self, text: String) {
        if self.thought_completed || text.trim().is_empty() {
            return;
        }
        let duration = self
            .model_turn_started_at
            .take()
            .map(|started| started.elapsed())
            .unwrap_or_default();
        let _ = self
            .events
            .send(ChatEvent::ThoughtCompleted { text, duration })
            .await;
        self.thought_completed = true;
    }
}

#[async_trait]
impl ToolLoopObserver for ChatLoopObserver {
    /// Share the turn so far: every call has its result here.
    async fn after_tool_results(&mut self, conversation: &Conversation, _tokens: u64) {
        let turn = conversation
            .messages
            .get(self.turn_start..)
            .map(<[ChatMessage]>::to_vec)
            .unwrap_or_default();
        self.progress.set(turn);
    }

    async fn take_joined_messages(&mut self, answered: bool) -> Vec<ChatMessage> {
        let steered = if answered {
            self.inbox.take_or_close()
        } else {
            self.inbox.take()
        };
        let mut joined = Vec::new();
        for message in steered {
            let _ = self
                .events
                .send(ChatEvent::MessageJoined {
                    id: message.id,
                    messages: message.messages.clone(),
                    by: message.by,
                })
                .await;
            joined.extend(message.messages);
        }
        self.joined.extend(joined.iter().cloned());
        joined
    }

    async fn before_model_turn(&mut self, turn: u32) -> Result<(), ChatFailure> {
        self.model_turn_started_at = Some(Instant::now());
        self.model_turn = Some((turn, Instant::now()));
        self.emit_tokens = true;
        self.content_was_streamed = false;
        self.streamed_reasoning.clear();
        self.thought_completed = false;
        Ok(())
    }

    async fn on_model_response(&mut self, response: &ChatResponse) {
        // WHY logged: a chat turn's time is otherwise invisible next to the
        // workers', which log every step.
        if let Some((turn, started)) = self.model_turn.take() {
            let usage = response
                .telemetry
                .as_ref()
                .map(|telemetry| &telemetry.usage);
            tracing::info!(
                turn,
                elapsed_ms = started.elapsed().as_millis() as u64,
                tool_calls = response.tool_calls.len(),
                input_tokens = usage.and_then(|usage| usage.input_tokens),
                output_tokens = usage.and_then(|usage| usage.output_tokens),
                reasoning_tokens = usage.and_then(|usage| usage.reasoning_tokens),
                "chat model turn done"
            );
        }
        if let Some(telemetry) = &response.telemetry {
            let _ = self
                .events
                .send(ChatEvent::LlmCallCompleted(telemetry.clone()))
                .await;
        }
        self.emit_tokens = response.tool_calls.is_empty();
        let mut thought = response.reasoning.clone();
        if !self.emit_tokens && !self.content_was_streamed && !response.content.trim().is_empty() {
            if !thought.is_empty() {
                thought.push_str("\n\n");
            }
            thought.push_str(&response.content);
        }
        self.complete_thought(thought).await;
        self.model_turn_started_at = None;
    }

    async fn on_reasoning(&mut self, delta: &str) {
        if self.thought_completed {
            return;
        }
        self.streamed_reasoning.push_str(delta);
        let _ = self
            .events
            .send(ChatEvent::ThoughtDelta(delta.to_string()))
            .await;
    }

    async fn on_retry(&mut self, status: &ChatRetryStatus) {
        if status.reset_partial {
            self.emit_tokens = true;
            self.content_was_streamed = false;
            self.streamed_reasoning.clear();
            self.thought_completed = false;
        }
        let _ = self.events.send(ChatEvent::Retry(status.clone())).await;
    }

    async fn on_context_pressure(&mut self, estimated_tokens: u64, percent: u8) {
        let _ = self
            .events
            .send(ChatEvent::ContextWarning {
                estimated_tokens,
                percent,
            })
            .await;
    }

    async fn on_token(&mut self, token: &str) {
        let reasoning = std::mem::take(&mut self.streamed_reasoning);
        self.complete_thought(reasoning).await;
        self.content_was_streamed = true;
        if self.emit_tokens {
            let _ = self.events.send(ChatEvent::Token(token.to_string())).await;
        }
    }

    async fn on_token_usage(&mut self, total: u64) {
        self.run_tokens = total;
        let _ = self
            .events
            .send(ChatEvent::TokenUsage(self.starting_token_usage + total))
            .await;
    }

    /// WHY always: a chat turn's confirmations are per call and decided
    /// before anything runs, and only shared (read or independent) tools
    /// are batched.
    fn allows_concurrent_tools(&self) -> bool {
        true
    }

    async fn on_tool_call(&mut self, call: &ToolCall) {
        let _ = self
            .events
            .send(ChatEvent::ToolCallMade {
                id: call.id.clone(),
                name: call.name.clone(),
                args: call.args.clone(),
            })
            .await;
    }

    fn tool_output_sink(&self, call: &ToolCall) -> Option<Arc<dyn ToolOutputSink>> {
        Some(Arc::new(ChatToolOutputSink::new(
            self.events.clone(),
            call.id.clone(),
        )))
    }

    async fn before_tool_call(&mut self, call: &ToolCall, def: &ToolDef) -> ToolDecision {
        if !def.is_destructive || self.allow_destructive {
            return ToolDecision::Execute;
        }

        let details = crate::tool::call_to_allow(def, &call.args);
        let (tx, rx) = tokio::sync::oneshot::channel::<ConfirmationAction>();
        let _ = self
            .events
            .send(ChatEvent::ConfirmRequest {
                id: call.id.clone(),
                name: call.name.clone(),
                details,
                response: tx,
            })
            .await;

        match rx.await {
            Ok(ConfirmationAction::AllowOnce) => ToolDecision::Execute,
            Ok(ConfirmationAction::AllowSession) => {
                self.allow_destructive = true;
                ToolDecision::Execute
            }
            Ok(ConfirmationAction::AllowDir) => ToolDecision::Execute,
            Ok(ConfirmationAction::AskAgent(message)) => ToolDecision::AddUserMessage {
                result: ToolResult::Error(format!(
                    "{} was not run; the user asked the agent: {}",
                    call.name, message
                )),
                message,
            },
            // WHY no "destructive": a delegation asks too, and is not one
            // (I-082 F19).
            Ok(ConfirmationAction::Deny) | Err(_) => ToolDecision::Skip(ToolResult::Error(
                format!("{} was not run: {NOT_ALLOWED}", call.name),
            )),
        }
    }

    async fn on_tool_result(
        &mut self,
        call: &ToolCall,
        result: &ToolResult,
        elapsed: std::time::Duration,
    ) {
        tracing::info!(
            tool = %call.name,
            ok = matches!(result, ToolResult::Text(_)),
            elapsed_ms = elapsed.as_millis() as u64,
            "chat tool call done"
        );
        match result {
            ToolResult::Text(text) => {
                let _ = self
                    .events
                    .send(ChatEvent::ToolSuccess {
                        id: call.id.clone(),
                        output: text.clone(),
                    })
                    .await;
            }
            ToolResult::Error(error) => {
                let _ = self
                    .events
                    .send(ChatEvent::ToolError {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        error: error.clone(),
                    })
                    .await;
            }
        }
    }

    async fn on_max_turns(&mut self, message: &str) {
        let _ = self.events.send(ChatEvent::Token(message.into())).await;
    }
}

#[cfg(test)]
mod steering_tests;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Asks for `probe` once, then answers; records what the agent's
    /// progress held at each call.
    struct ProbingBackend {
        progress: std::sync::Mutex<Option<TurnProgress>>,
        seen: std::sync::Mutex<Vec<Vec<ChatMessage>>>,
    }

    #[async_trait]
    impl ChatBackend for ProbingBackend {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            let snapshot = self
                .progress
                .lock()
                .unwrap()
                .as_ref()
                .map(TurnProgress::snapshot)
                .unwrap_or_default();
            self.seen.lock().unwrap().push(snapshot);
            let asked = messages
                .iter()
                .any(|message| !message.tool_calls.is_empty());
            Ok(ChatResponse {
                content: if asked { "done".into() } else { String::new() },
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: if asked {
                    Vec::new()
                } else {
                    vec![ToolCall {
                        id: "call-1".into(),
                        name: "probe".into(),
                        args: json!({}),
                    }]
                },
                token_usage: 1,
                telemetry: None,
            })
        }
    }

    struct Probe;

    #[async_trait]
    impl crate::tool::Tool for Probe {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: "probe".into(),
                description: "probe".into(),
                input_schema: json!({"type": "object", "properties": {}}),
                is_destructive: false,
            }
        }

        async fn call(&self, _args: serde_json::Value) -> ToolResult {
            ToolResult::Text("probed".into())
        }
    }

    /// I-094 S3, ADR-0022 Decision 1: while a turn runs its progress holds
    /// its request and each completed batch; once it ends, nothing.
    #[tokio::test]
    async fn a_running_turn_shares_its_request_and_completed_batches() {
        let backend = Arc::new(ProbingBackend {
            progress: std::sync::Mutex::new(None),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let mut agent = ConversationalAgent::new(
            backend.clone(),
            vec![Arc::new(Probe)],
            ChatConfig::default(),
        );
        let progress = agent.progress_handle();
        *backend.progress.lock().unwrap() = Some(progress.clone());
        let (events, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        agent.process_turn("look".into(), events).await.unwrap();

        let seen = backend.seen.lock().unwrap().clone();
        let roles = |messages: &[ChatMessage]| -> Vec<crate::tool::ChatRole> {
            messages.iter().map(|message| message.role).collect()
        };
        assert_eq!(
            roles(&seen[0]),
            [crate::tool::ChatRole::User],
            "the request first"
        );
        assert_eq!(seen[0][0].content, "look");
        assert_eq!(
            roles(&seen[1]),
            [
                crate::tool::ChatRole::User,
                crate::tool::ChatRole::Assistant,
                crate::tool::ChatRole::Tool,
            ],
            "then the completed batch"
        );
        assert!(
            progress.snapshot().is_empty(),
            "nothing once the turn ended"
        );
    }

    /// The next live snapshot, or a panic naming what arrived instead.
    fn live_event(rx: &mut mpsc::Receiver<ChatEvent>) -> (String, String, u64) {
        match rx.try_recv().expect("a live output event") {
            ChatEvent::ToolOutput {
                id,
                text,
                total_lines,
            } => (id, text, total_lines),
            other => panic!("expected a live output event, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn live_output_keeps_the_newest_tail_and_counts_every_line() {
        let (events, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let sink = ChatToolOutputSink::new(events, "call-1".into());

        sink.output(ToolOutputStream::Stdout, b"one\ntwo\n");
        assert_eq!(
            live_event(&mut rx),
            ("call-1".into(), "one\ntwo\n".into(), 2)
        );

        // Too soon for another snapshot; the finish flush carries it.
        sink.output(ToolOutputStream::Stdout, b"three\n");
        assert!(rx.try_recv().is_err());
        sink.finish();
        assert_eq!(
            live_event(&mut rx),
            ("call-1".into(), "one\ntwo\nthree\n".into(), 3)
        );
    }

    #[tokio::test]
    async fn live_output_keeps_a_split_utf8_character_whole() {
        let (events, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let sink = ChatToolOutputSink::new(events, "call-1".into());
        let bytes = "界".as_bytes();

        sink.output(ToolOutputStream::Stdout, &bytes[..1]);
        assert!(rx.try_recv().is_err(), "a partial character waits");
        sink.output(ToolOutputStream::Stdout, &bytes[1..]);
        let (_, text, _) = live_event(&mut rx);
        assert_eq!(text, "界");
        assert!(!text.contains('\u{FFFD}'));
    }

    #[tokio::test]
    async fn live_output_keeps_a_split_character_whole_across_streams() {
        let (events, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let sink = ChatToolOutputSink::new(events, "call-1".into());
        let bytes = "界".as_bytes();

        // A stderr chunk arrives between the two halves of one stdout glyph.
        sink.output(ToolOutputStream::Stdout, &bytes[..1]);
        sink.output(ToolOutputStream::Stderr, b"err\n");
        sink.output(ToolOutputStream::Stdout, &bytes[1..]);
        sink.finish();

        let mut latest = None;
        while let Ok(event) = rx.try_recv() {
            if let ChatEvent::ToolOutput {
                text, total_lines, ..
            } = event
            {
                latest = Some((text, total_lines));
            }
        }
        let (text, total_lines) = latest.expect("a final live snapshot");
        assert!(text.contains('界'), "{text:?}");
        assert!(text.contains("err"), "{text:?}");
        assert!(!text.contains('\u{FFFD}'), "{text:?}");
        assert_eq!(total_lines, 2, "{text:?}");
    }

    #[tokio::test]
    async fn live_output_keeps_only_the_newest_tail() {
        let (events, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let sink = ChatToolOutputSink::new(events, "call-1".into());
        let line = format!("{}\n", "x".repeat(1024));
        let lines = TOOL_LIVE_TAIL_BYTES / line.len() + 8;

        for _ in 0..lines {
            sink.output(ToolOutputStream::Stdout, line.as_bytes());
        }
        sink.finish();
        let mut latest = None;
        while let Ok(event) = rx.try_recv() {
            if let ChatEvent::ToolOutput {
                text, total_lines, ..
            } = event
            {
                latest = Some((text, total_lines));
            }
        }
        let (text, total) = latest.expect("a final live snapshot");
        assert!(
            text.len() <= TOOL_LIVE_TAIL_BYTES,
            "the tail stays bounded: {} bytes",
            text.len()
        );
        assert_eq!(total, lines as u64);
        assert!(
            text.starts_with('\n') || text.starts_with('x'),
            "whole line"
        );
    }

    #[tokio::test]
    async fn live_output_keeps_a_long_line_that_ends_past_the_tail_cap() {
        let (events, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let sink = ChatToolOutputSink::new(events, "call-1".into());
        // One line longer than the cap, then its newline. Trimming through
        // that newline would leave the live tail empty.
        let line = "x".repeat(TOOL_LIVE_TAIL_BYTES + 1024);
        sink.output(ToolOutputStream::Stdout, line.as_bytes());
        sink.output(ToolOutputStream::Stdout, b"\n");
        sink.finish();

        let mut latest = None;
        while let Ok(event) = rx.try_recv() {
            if let ChatEvent::ToolOutput {
                text, total_lines, ..
            } = event
            {
                latest = Some((text, total_lines));
            }
        }
        let (text, total_lines) = latest.expect("a final live snapshot");
        assert!(!text.is_empty(), "the long line stays visible");
        assert!(text.len() <= TOOL_LIVE_TAIL_BYTES, "{} bytes", text.len());
        assert_eq!(total_lines, 1);
    }

    #[tokio::test]
    async fn tool_success_event_keeps_the_complete_output() {
        let (events, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let mut observer = ChatLoopObserver {
            progress: TurnProgress::default(),
            turn_start: 0,
            events,
            allow_destructive: false,
            starting_token_usage: 0,
            model_turn_started_at: None,
            model_turn: None,
            emit_tokens: true,
            content_was_streamed: false,
            streamed_reasoning: String::new(),
            thought_completed: false,
            run_tokens: 0,
            inbox: TurnInbox::default(),
            joined: Vec::new(),
        };
        let call = ToolCall {
            id: "call-1".into(),
            name: "read_file".into(),
            args: json!({}),
        };
        let output = "界".repeat(200);

        observer
            .on_tool_result(
                &call,
                &ToolResult::Text(output.clone()),
                std::time::Duration::ZERO,
            )
            .await;

        assert!(matches!(
            rx.recv().await,
            Some(ChatEvent::ToolSuccess {
                id,
                output: event_output
            }) if id == "call-1" && event_output == output
        ));
    }

    #[test]
    fn synchronous_stream_delivery_reports_saturation_and_ignores_closed_receivers() {
        let (sender, receiver) = mpsc::channel(1);

        assert!(try_send_stream_delta(&sender, ChatStreamDelta::content("first")).is_ok());
        assert_eq!(
            try_send_stream_delta(&sender, ChatStreamDelta::content("second")),
            Err(ChatStreamSaturated)
        );

        drop(receiver);
        assert!(try_send_stream_delta(&sender, ChatStreamDelta::content("ignored")).is_ok());
    }
}
