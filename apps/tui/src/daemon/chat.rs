use std::sync::Arc;

use async_trait::async_trait;
use koteli_application::protocol_conversion::{
    ClientAgentStep, chat_agent_event_to_core, chat_failure_to_core, chat_message_from_core,
    chat_request_from_core, chat_request_to_core, chat_response_to_core,
    confirmation_action_from_core, failed_turn_from_core,
};
use koteli_client::{ClientError, DaemonClient};
use koteli_core::chat::{
    CHAT_EVENT_CHANNEL_CAPACITY, CHAT_STREAM_CHANNEL_CAPACITY, ChatBackend, ChatEvent, ChatFailure,
    ChatResponse, ConfirmationAction, FailedTurn, LlmRequestContext,
};
use koteli_core::tool::{ChatMessage, ToolDef};
use koteli_protocol::{
    CHAT_AGENT_PURPOSE, ChatAgentStartParams, ChatSessionCancelledResult, ChatSessionDelta,
    ChatSessionResolveResult, ChatSessionStatus, DaemonEndpoint, ProtocolErrorCode,
    SessionMessagesParams, SessionSendParams,
};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::{mpsc, oneshot};

use super::{ChatSessionLedger, SharedDaemonEndpoint};
use crate::model::chat::{
    AgentTurnResult, StartedRun, SteerOutcome, TurnInput, TurnLauncher, TurnRequest, TurnStream,
};

const NOT_CONNECTED: &str = "Not connected to the daemon; reconnect to send";

/// How often a lost attachment is re-established before the turn is reported
/// lost, and how long to wait before each try.
///
/// WHY: the daemon runs the turn whether or not this client is watching, so a
/// dropped connection is not the turn failing. Giving up at once would offer a
/// retry for a turn that may still finish — and so run it twice. Bounded, so a
/// daemon that is really gone still ends the turn within about a second.
const REATTACH_ATTEMPTS: u32 = 3;
const REATTACH_BACKOFF: std::time::Duration = std::time::Duration::from_millis(250);

pub(crate) struct LiveChatObservation {
    pub(crate) initial_messages: Vec<ChatMessage>,
    pub(crate) event_rx: mpsc::Receiver<ChatEvent>,
    pub(crate) result_rx: oneshot::Receiver<AgentTurnResult>,
    pub(crate) task: tokio::task::JoinHandle<()>,
    pub(crate) status: ChatSessionStatus,
    /// How long the turn had run when it was found, or took if it has
    /// ended; `None` from an older daemon.
    pub(crate) elapsed: Option<std::time::Duration>,
}

/// Plain completions through the daemon, for work that is not an agent turn
/// (conversation compaction).
pub struct DaemonChatBackend {
    endpoint: SharedDaemonEndpoint,
    profile_name: String,
}

impl DaemonChatBackend {
    pub fn new(endpoint: SharedDaemonEndpoint, profile_name: impl Into<String>) -> Self {
        Self {
            endpoint,
            profile_name: profile_name.into(),
        }
    }

    async fn connect(&self) -> Result<DaemonClient, ChatFailure> {
        let endpoint = self
            .endpoint
            .current()
            .ok_or_else(|| daemon_failure(NOT_CONNECTED))?;
        DaemonClient::connect_endpoint(endpoint)
            .await
            .map_err(client_failure)
    }
}

#[async_trait]
impl ChatBackend for DaemonChatBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.chat_with_context(
            messages,
            system_prompt,
            tools,
            &LlmRequestContext::default(),
        )
        .await
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        let mut client = self.connect().await?;
        client
            .chat_completion(chat_request_from_core(
                Some(self.profile_name.clone()),
                messages,
                system_prompt,
                tools,
                request_context,
            ))
            .await
            .map_err(client_failure)
            .map(chat_response_to_core)
    }
}

/// Starts a tab's turns in the daemon, which runs the agent loop and every
/// tool it calls. The tab only renders the turn and answers its questions.
pub(crate) struct DaemonTurnLauncher {
    endpoint: SharedDaemonEndpoint,
    profile_name: String,
    root: String,
}

impl DaemonTurnLauncher {
    pub(crate) fn new(
        endpoint: SharedDaemonEndpoint,
        profile_name: impl Into<String>,
        root: impl Into<String>,
    ) -> Self {
        Self {
            endpoint,
            profile_name: profile_name.into(),
            root: root.into(),
        }
    }
}

impl TurnLauncher for DaemonTurnLauncher {
    fn outlives_client(&self) -> bool {
        true
    }

    fn steer(
        &self,
        conversation_id: String,
        id: String,
        messages: Vec<ChatMessage>,
    ) -> Option<oneshot::Receiver<SteerOutcome>> {
        let (outcome_tx, outcome) = oneshot::channel();
        let endpoint = self.endpoint.clone();
        tokio::spawn(async move {
            let params = koteli_protocol::SessionSteerParams {
                session_id: conversation_id,
                id,
                messages: messages.into_iter().map(chat_message_from_core).collect(),
            };
            let _ = outcome_tx.send(steer_in_daemon(endpoint, params).await);
        });
        Some(outcome)
    }

    fn launch(&self, request: TurnRequest) -> TurnStream {
        let (event_tx, events) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result) = oneshot::channel();
        let run = StartedRun::default();
        let task = tokio::spawn(run_daemon_turn(
            self.endpoint.clone(),
            agent_start_params(self.profile_name.clone(), self.root.clone(), request),
            run.clone(),
            event_tx,
            result_tx,
        ));
        TurnStream {
            events,
            result,
            task,
            run,
        }
    }
}

/// Describe `request` as the daemon's start parameters.
fn agent_start_params(
    profile_name: String,
    root: String,
    request: TurnRequest,
) -> ChatAgentStartParams {
    let (messages, retry) = match request.input {
        TurnInput::Fresh(messages) => (
            messages.into_iter().map(chat_message_from_core).collect(),
            None,
        ),
        TurnInput::Retry(failed) => (
            Vec::new(),
            Some(failed_turn_from_core(anchor_prepared_retry(
                failed,
                request.history.len(),
            ))),
        ),
    };
    ChatAgentStartParams {
        skill: request.skill,
        conversation_id: request.conversation_id,
        root,
        history: request
            .history
            .into_iter()
            .map(chat_message_from_core)
            .collect(),
        messages,
        retry,
        previous_manifest: request.previous_manifest,
        profile: Some(profile_name),
        model_profile: request.model_profile,
        model: request.model,
        reasoning_effort: request.config.reasoning_effort,
        system_prompt: Some(request.config.system_prompt),
        allow_destructive: request.config.allow_destructive,
        interactive_input: true,
        unattended: request.unattended,
    }
}

/// Send `params` into its session's running turn; anything but the daemon
/// taking it is [`SteerOutcome::Refused`], so the message waits for the next
/// turn.
async fn steer_in_daemon(
    endpoint: SharedDaemonEndpoint,
    params: koteli_protocol::SessionSteerParams,
) -> SteerOutcome {
    let Some(current) = endpoint.current() else {
        return SteerOutcome::Refused;
    };
    let steered = match DaemonClient::connect_endpoint(current).await {
        Ok(mut client) => client.session_steer(params).await,
        Err(error) => Err(error),
    };
    match steered {
        Ok(result) => match result.joined {
            koteli_protocol::SteerJoined::Turn => SteerOutcome::Turn,
            koteli_protocol::SteerJoined::Task => SteerOutcome::Task(result.joined_task),
        },
        Err(error) => {
            tracing::debug!(%error, "the running turn did not take the message; it waits for the next");
            SteerOutcome::Refused
        }
    }
}

/// Pin a prepared-form retry to the history it is sent with.
///
/// WHY: a prepared retry holds its prompt outside the history and replays it
/// after whatever the history now is. Its recorded offsets date from when it
/// failed; if the history has since shrunk (compaction rewrote it), they point
/// past its end and the daemon rightly refuses them. The only boundary that
/// means "after the current history" is the history's length. A checkpoint
/// retry names messages inside the history, so its offsets are left alone.
fn anchor_prepared_retry(mut failed: FailedTurn, history_len: usize) -> FailedTurn {
    if !failed.prepared.is_empty() && failed.checkpoint_len == failed.turn_start {
        failed.turn_start = history_len;
        failed.checkpoint_len = history_len;
    }
    failed
}

/// Start `params`'s turn: with only its new messages when the daemon's
/// stored copy is the tab's history (ADR-0015), else as an import of it.
///
/// WHY the check: the daemon's copy is the one several clients share, so a
/// send must not run on a different one. Anything uncertain (no stored copy,
/// an older daemon, a copy that differs, a retry) imports, as every turn did
/// before.
async fn start_turn(
    client: &mut DaemonClient,
    params: ChatAgentStartParams,
) -> Result<koteli_protocol::ChatSessionStartResult, ClientError> {
    if params.retry.is_none()
        && daemon_holds(client, &params.conversation_id, &params.history).await
    {
        let send = SessionSendParams {
            session_id: params.conversation_id.clone(),
            root: params.root.clone(),
            messages: params.messages.clone(),
            retry: false,
            profile: params.profile.clone(),
            model_profile: params.model_profile.clone(),
            model: params.model.clone(),
            reasoning_effort: params.reasoning_effort,
            system_prompt: params.system_prompt.clone(),
            allow_destructive: params.allow_destructive,
            interactive_input: params.interactive_input,
            unattended: params.unattended,
            skill: params.skill.clone(),
        };
        match client.session_send(send).await {
            Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                ..
            }) => {}
            sent => return sent,
        }
    }
    client.chat_agent_start(params).await
}

/// Whether the daemon stores `history` as the conversation: the same length,
/// ending in the same message.
async fn daemon_holds(
    client: &mut DaemonClient,
    conversation_id: &str,
    history: &[koteli_protocol::ChatMessage],
) -> bool {
    let Some(last) = history.last() else {
        return false;
    };
    let len = u64::try_from(history.len()).unwrap_or(u64::MAX);
    let page = client
        .session_messages(SessionMessagesParams {
            session_id: conversation_id.to_owned(),
            offset: len - 1,
            limit: Some(1),
        })
        .await;
    page.is_ok_and(|page| {
        page.summary.message_count == len
            && page.messages.first().is_some_and(|kept| {
                kept.role == last.role
                    && kept.content == last.content
                    && kept.tool_call_id == last.tool_call_id
            })
    })
}

/// Start one turn in the daemon and relay it until it ends.
///
/// A turn that never starts reports only its error. The unsent result tells
/// the model to fall back to its pre-turn snapshot, so the prompt stays
/// retryable.
async fn run_daemon_turn(
    endpoint: SharedDaemonEndpoint,
    params: ChatAgentStartParams,
    run: StartedRun,
    events: mpsc::Sender<ChatEvent>,
    result: oneshot::Sender<AgentTurnResult>,
) {
    let Some(current) = endpoint.current() else {
        let _ = events
            .send(ChatEvent::Error(daemon_failure(NOT_CONNECTED)))
            .await;
        return;
    };
    let conversation_id = params.conversation_id.clone();
    let started = match DaemonClient::connect_endpoint(current.clone()).await {
        Ok(mut client) => start_turn(&mut client, params)
            .await
            .map(|started| (client, started)),
        Err(error) => Err(error),
    };
    let (client, started) = match started {
        Ok(started) => started,
        Err(error) => {
            let _ = events.send(ChatEvent::Error(client_failure(error))).await;
            return;
        }
    };
    // This tab renders the turn itself: the live monitor must never re-attach
    // to it.
    endpoint
        .sessions()
        .record(&conversation_id, &started.session_id);
    // One turn starts one run, so nothing else sets it.
    run.get_or_init(|| started.session_id.clone());
    follow_agent_session(
        current,
        &client,
        started.session_id,
        started.next_cursor,
        Follower::Owner,
        events,
        result,
    )
    .await;
}

/// Whose turn a tab is following, which decides what a failure leaves in it.
#[derive(Debug, Clone, PartialEq)]
enum Follower {
    /// This tab started the turn and owns its retry.
    Owner,
    /// Another client's turn, shown here. The owner keeps the retry, and a
    /// failed turn stays shown with its prompt — as it was when this tab
    /// attached — because only the owner merges that prompt into history.
    Observer { messages: Vec<ChatMessage> },
}

/// Attach to one agent session and relay it to the model until it ends.
///
/// A lost attachment — a dropped connection, or this client falling behind
/// what the session keeps — is re-established where it left off, up to
/// [`REATTACH_ATTEMPTS`] times in a row. Anything else ends the relay.
async fn follow_agent_session(
    endpoint: DaemonEndpoint,
    client: &DaemonClient,
    session_id: String,
    cursor: u64,
    follower: Follower,
    events: mpsc::Sender<ChatEvent>,
    result: oneshot::Sender<AgentTurnResult>,
) {
    let mut relay = DeltaRelay {
        result: Some(result),
        follower,
        next_cursor: cursor,
        session_id: session_id.clone(),
    };
    let confirm =
        |id, answer| forward_confirmation(endpoint.clone(), session_id.clone(), id, answer);
    let mut failures = 0;
    loop {
        let attached_at = relay.next_cursor;
        let (delta_tx, delta_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
        // WHY a settled prompt for both: one answered in another client
        // closes here at once. WHY a turn's opening message only when
        // observing: this tab shows its own already, and needs no name for
        // it. WHY a joined message for both: it shows where in the turn it
        // joined, whoever sent it.
        let events_wanted: &[&str] = match relay.follower {
            Follower::Owner => &[
                koteli_protocol::EVENT_PROMPT_RESOLVED,
                koteli_protocol::EVENT_MESSAGE_JOINED,
            ],
            Follower::Observer { .. } => &[
                koteli_protocol::EVENT_PROMPT_RESOLVED,
                koteli_protocol::EVENT_USER_MESSAGE,
                koteli_protocol::EVENT_MESSAGE_JOINED,
            ],
        };
        let attach = client.chat_session_attach_with_events(
            session_id.clone(),
            attached_at,
            events_wanted,
            delta_tx,
        );
        let (attached, listening) = tokio::join!(attach, relay.relay(delta_rx, &events, &confirm));
        if !listening {
            return;
        }
        let error = match attached {
            Ok(_) => return,
            Err(error) => error,
        };
        // Only consecutive failures count: an attachment that relayed
        // anything proved the daemon reachable.
        failures = if relay.next_cursor > attached_at {
            1
        } else {
            failures + 1
        };
        if !is_lost_attachment(&error) || failures > REATTACH_ATTEMPTS {
            let _ = events.send(ChatEvent::Error(attach_failure(error))).await;
            return;
        }
        tokio::time::sleep(REATTACH_BACKOFF).await;
        // Past a gap the session keeps only newer updates. Resuming at the
        // oldest of them skips what is gone; the transcript that ends the turn
        // restores the whole conversation regardless.
        if let Some(oldest) = oldest_retained_cursor(&endpoint, &session_id).await {
            relay.next_cursor = relay.next_cursor.max(oldest);
        }
    }
}

/// Relay state that survives re-attaching to the same session.
struct DeltaRelay {
    result: Option<oneshot::Sender<AgentTurnResult>>,
    follower: Follower,
    /// The first cursor not yet relayed: where a re-attach resumes.
    next_cursor: u64,
    session_id: String,
}

impl DeltaRelay {
    /// Relay one attachment's deltas to the model as core events.
    ///
    /// `confirm` receives each question's id with the channel its answer
    /// arrives on. Returns `false` once the model stops listening; keeps
    /// draining then, so the attachment can finish instead of blocking on a
    /// full channel.
    async fn relay(
        &mut self,
        mut deltas: mpsc::Receiver<ChatSessionDelta>,
        events: &mpsc::Sender<ChatEvent>,
        confirm: &impl Fn(String, oneshot::Receiver<ConfirmationAction>),
    ) -> bool {
        while let Some(delta) = deltas.recv().await {
            self.next_cursor = self.next_cursor.max(delta.cursor.saturating_add(1));
            // Text-only deltas belong to plain completions; an agent session
            // carries every step in `event`.
            let Some(event) = delta.event else { continue };
            let event = match chat_agent_event_to_core(*event) {
                ClientAgentStep::Event(event) => event,
                ClientAgentStep::Confirm { event, id, answer } => {
                    confirm(id, answer);
                    event
                }
                // WHY skipped: this tab already shows the turn's messages, as
                // its own prompt or from the session's request when it
                // follows another client's turn; it does not ask for these.
                // An observed turn names its sender (ADR-0016 Decision 5).
                ClientAgentStep::UserMessage {
                    messages,
                    by_client,
                } => {
                    if !matches!(self.follower, Follower::Observer { .. }) {
                        continue;
                    }
                    ChatEvent::UserMessage {
                        messages,
                        by: by_client,
                    }
                }
                ClientAgentStep::Transcript {
                    messages,
                    failed_turn,
                } => {
                    // INVARIANT: the daemon publishes the transcript before
                    // `Done` and before a failure, so the model finds the
                    // result waiting when the turn's end arrives.
                    if let Some(result) = self.result.take() {
                        let _ = result.send(turn_result(
                            &self.follower,
                            messages,
                            failed_turn,
                            &self.session_id,
                        ));
                    }
                    continue;
                }
            };
            if events.send(event).await.is_err() {
                while deltas.recv().await.is_some() {}
                return false;
            }
        }
        true
    }
}

/// Whether an attachment ended without its turn ending: the connection went
/// away, or this client fell behind the replay the session keeps.
fn is_lost_attachment(error: &ClientError) -> bool {
    match error {
        ClientError::Io(_) | ClientError::ConnectionClosed | ClientError::ConnectionRefused(_) => {
            true
        }
        // The daemon reports a replay gap as a conflict.
        ClientError::Daemon {
            code: Some(ProtocolErrorCode::Conflict),
            ..
        } => !is_interrupted_error(error),
        _ => false,
    }
}

/// The failure a turn's relay ends with.
fn attach_failure(error: ClientError) -> ChatFailure {
    if is_interrupted_error(&error) {
        ChatFailure::invalid("chat session interrupted")
    } else {
        client_failure(error)
    }
}

/// The oldest update `session_id` still replays, or `None` when the daemon
/// cannot be asked.
async fn oldest_retained_cursor(endpoint: &DaemonEndpoint, session_id: &str) -> Option<u64> {
    let mut client = DaemonClient::connect_endpoint(endpoint.clone())
        .await
        .ok()?;
    let state = client.chat_session_get(session_id).await.ok()?;
    Some(state.oldest_cursor)
}

/// What a finished turn leaves in the tab following it.
fn turn_result(
    follower: &Follower,
    messages: Vec<ChatMessage>,
    failed_turn: Option<FailedTurn>,
    session_id: &str,
) -> AgentTurnResult {
    let session_id = Some(session_id.to_owned());
    match (follower, failed_turn) {
        (Follower::Owner, failed_turn) => AgentTurnResult {
            messages,
            failed_turn,
            session_id,
        },
        (Follower::Observer { .. }, None) => AgentTurnResult {
            messages,
            failed_turn: None,
            session_id,
        },
        (Follower::Observer { messages: shown }, Some(_)) => AgentTurnResult {
            messages: shown.clone(),
            failed_turn: None,
            session_id,
        },
    }
}

/// Send one answer back to the daemon once the user gives it.
///
/// Runs on its own connection: the attachment holds the session's stream, and
/// a question can be answered while it keeps streaming.
fn forward_confirmation(
    endpoint: DaemonEndpoint,
    session_id: String,
    confirmation_id: String,
    answer: oneshot::Receiver<ConfirmationAction>,
) {
    tokio::spawn(async move {
        // Dropped unanswered: the prompt closed without a decision, which the
        // daemon's expiry turns into a denial.
        let Ok(action) = answer.await else {
            return;
        };
        let delivered = match DaemonClient::connect_endpoint(endpoint).await {
            Ok(mut client) => client
                .chat_agent_confirm(
                    session_id,
                    confirmation_id,
                    confirmation_action_from_core(action),
                )
                .await
                .map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = delivered {
            tracing::warn!("chat confirmation could not reach the daemon: {error}");
        }
    });
}

fn client_failure(error: koteli_client::ClientError) -> ChatFailure {
    match error {
        koteli_client::ClientError::Chat(failure) => chat_failure_to_core(*failure),
        error => daemon_failure(error.to_string()),
    }
}

fn daemon_failure(message: impl Into<String>) -> ChatFailure {
    LLMError::provider_error("kotelid", ProviderErrorKind::Network, None, None, message).into()
}

/// The connection a look for a live turn leaves for the next one.
///
/// WHY kept: an idle TUI looks once a second, and each connection of its own
/// was a login and a status more for the daemon to answer and log (T-512).
#[derive(Clone, Default)]
pub(crate) struct LiveLink(Arc<std::sync::Mutex<Option<DaemonClient>>>);

impl LiveLink {
    /// The kept connection, if it goes to `endpoint`.
    fn take(&self, endpoint: &DaemonEndpoint) -> Option<DaemonClient> {
        self.slot()
            .take()
            .filter(|client| client.endpoint() == endpoint)
    }

    fn keep(&self, client: DaemonClient) {
        *self.slot() = Some(client);
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<DaemonClient>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Resolve the conversation's newest daemon session and, when it holds
/// something this tab does not show, follow it.
///
/// Sessions this process already accounted for (its own turns, or ones it
/// followed to their end) are never observed again, and neither is a
/// stopped conversation's finished session: its owner recorded the
/// interruption, and replaying it only stacks a second marker. Only agent
/// sessions are followed: a turn is one of them from its prompt to its end.
pub(crate) async fn observe_live_conversation(
    endpoint: DaemonEndpoint,
    link: LiveLink,
    ledger: ChatSessionLedger,
    conversation_id: String,
    known_message_count: usize,
    resolve_attempts: usize,
) -> Result<Option<LiveChatObservation>, String> {
    let look = async |client: &mut DaemonClient| {
        live_run(
            client,
            &ledger,
            &conversation_id,
            known_message_count,
            resolve_attempts,
        )
        .await
    };
    let kept = match link.take(&endpoint) {
        // WHY a daemon's own refusal is the answer: any other failure is the
        // kept connection's, closed by a restart of the daemon, say.
        Some(mut client) => match look(&mut client).await {
            answer @ (Ok(_) | Err(ClientError::Daemon { .. })) => Some((client, answer)),
            Err(_) => None,
        },
        None => None,
    };
    let (client, found) = match kept {
        Some(kept) => kept,
        None => {
            let mut client = DaemonClient::connect_endpoint(endpoint.clone())
                .await
                .map_err(|error| error.to_string())?;
            let found = look(&mut client).await;
            (client, found)
        }
    };
    let Some(binding) = found.map_err(|error| error.to_string())? else {
        link.keep(client);
        return Ok(None);
    };

    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = oneshot::channel();
    let initial_messages = chat_request_to_core(binding.request.clone()).messages;
    let status = binding.status;
    let elapsed = binding.elapsed_ms.map(std::time::Duration::from_millis);
    // Followed to its end here (or detached by this tab's user, who then sees
    // the interruption marker): either way, never replayed again.
    ledger.record(&conversation_id, &binding.session_id);
    let follower = Follower::Observer {
        messages: initial_messages.clone(),
    };
    let task = tokio::spawn(async move {
        // Attach at the oldest update kept, not 0: one turn can outgrow the
        // replay, and a gap would end the observation before its transcript.
        follow_agent_session(
            endpoint,
            &client,
            binding.session_id,
            binding.oldest_cursor,
            follower,
            event_tx,
            result_tx,
        )
        .await;
    });
    Ok(Some(LiveChatObservation {
        initial_messages,
        event_rx,
        result_rx,
        task,
        status,
        elapsed,
    }))
}

/// The conversation's run worth following: one that runs, or one that ended
/// with more than the tab shows.
async fn live_run(
    client: &mut DaemonClient,
    ledger: &ChatSessionLedger,
    conversation_id: &str,
    known_message_count: usize,
    resolve_attempts: usize,
) -> Result<Option<ChatSessionResolveResult>, ClientError> {
    use koteli_protocol::ProtocolErrorCode::{MethodNotFound, NotFound};
    let mut attempts = resolve_attempts.max(1);
    let candidate = loop {
        attempts -= 1;
        match client.chat_session_resolve(conversation_id).await {
            Ok(candidate) => break candidate,
            Err(ClientError::Daemon {
                code: Some(NotFound),
                ..
            }) if attempts > 0 => {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(ClientError::Daemon {
                code: Some(MethodNotFound | NotFound),
                ..
            }) => return Ok(None),
            Err(error) => return Err(error),
        }
    };
    if candidate.request.request_context.purpose != CHAT_AGENT_PURPOSE
        || ledger.is_accounted(conversation_id, &candidate.session_id)
        || (candidate.interrupted && candidate.status != ChatSessionStatus::Running)
    {
        return Ok(None);
    }
    if candidate.status == ChatSessionStatus::Running {
        return Ok(Some(candidate));
    }
    // A finished turn is worth replaying only when this tab has not seen
    // it: its request outgrows what the tab already shows.
    let state = client
        .chat_session_get(candidate.session_id.clone())
        .await?;
    let finished = state.failure.is_some() || state.status == ChatSessionStatus::Completed;
    Ok((finished && known_message_count < candidate.request.messages.len()).then_some(candidate))
}

pub(crate) async fn cancel_live_conversation(
    endpoint: DaemonEndpoint,
    conversation_id: String,
) -> Result<ChatSessionCancelledResult, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    client
        .chat_session_cancel(conversation_id)
        .await
        .map_err(|error| error.to_string())
}

/// An attachment ending in a client stop is a clean detach, not a provider
/// error.
fn is_interrupted_error(error: &ClientError) -> bool {
    crate::model::chat::is_interruption_message(&error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_core::chat::ChatConfig;
    use koteli_protocol::frame as transport;
    use koteli_protocol::{
        ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentEvent, ChatCompletionResult,
        ChatConfirmationAction, ChatFailedTurn, ChatSessionDeltaFrame, ChatSessionResolveResult,
        ChatSessionResult, ChatSessionStartResult, RequestEnvelope, ResponseEnvelope, RpcMethod,
    };
    use tokio::net::{TcpListener, TcpStream};

    fn shared_endpoint(endpoint: DaemonEndpoint) -> SharedDaemonEndpoint {
        let shared = SharedDaemonEndpoint::default();
        shared.replace(Some(endpoint));
        shared
    }

    fn delta(cursor: u64, event: ChatAgentEvent) -> ChatSessionDelta {
        ChatSessionDelta {
            session_id: "turn-session".into(),
            cursor,
            reasoning: String::new(),
            content: String::new(),
            retry: None,
            event: Some(Box::new(event)),
        }
    }

    fn wire_messages(texts: &[&str]) -> Vec<koteli_protocol::ChatMessage> {
        texts
            .iter()
            .map(|text| koteli_protocol::ChatMessage::user(*text))
            .collect()
    }

    fn turn_request(input: TurnInput) -> TurnRequest {
        TurnRequest {
            skill: None,
            history: vec![ChatMessage::user("earlier")],
            input,
            config: ChatConfig {
                system_prompt: "be brief".into(),
                allow_destructive: true,
                ..ChatConfig::default()
            },
            previous_manifest: None,
            conversation_id: "conversation-1".into(),
            model_profile: None,
            model: None,
            unattended: None,
        }
    }

    async fn receive(stream: &mut TcpStream) -> RequestEnvelope {
        serde_json::from_value(transport::recv_frame(stream).await.unwrap().unwrap()).unwrap()
    }

    async fn answer_status_probe(stream: &mut TcpStream) {
        let status = receive(stream).await;
        assert_eq!(status.method, RpcMethod::DaemonStatus.as_str());
        transport::send_frame(
            stream,
            &ResponseEnvelope::ok(
                status.id,
                serde_json::json!({
                    "running_tasks": 0,
                    "queued_tasks": 0,
                    "total_events": 0,
                    "uptime_secs": 0
                }),
            ),
        )
        .await
        .unwrap();
    }

    async fn send_delta(stream: &mut TcpStream, request_id: u64, delta: ChatSessionDelta) {
        transport::send_frame(stream, &ChatSessionDeltaFrame { request_id, delta })
            .await
            .unwrap();
    }

    async fn finish_attachment(stream: &mut TcpStream, request_id: u64) {
        transport::send_frame(
            stream,
            &ResponseEnvelope::ok(
                request_id,
                serde_json::to_value(ChatCompletionResult {
                    content: "done".into(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 1,
                    telemetry: None,
                })
                .unwrap(),
            ),
        )
        .await
        .unwrap();
    }

    fn resolve_result(
        session_id: &str,
        status: ChatSessionStatus,
        interrupted: bool,
        purpose: &str,
    ) -> ChatSessionResolveResult {
        ChatSessionResolveResult {
            conversation_id: "conversation".into(),
            session_id: session_id.into(),
            status,
            next_cursor: 0,
            oldest_cursor: 0,
            request: koteli_protocol::ChatCompletionParams {
                profile_name: Some("architect".into()),
                messages: wire_messages(&["question"]),
                system_prompt: None,
                tools: Vec::new(),
                request_context: koteli_protocol::LlmRequestContext {
                    purpose: purpose.into(),
                    conversation_id: Some("conversation".into()),
                    ..Default::default()
                },
            },
            interrupted,
            elapsed_ms: None,
        }
    }

    async fn answer_resolve(stream: &mut TcpStream, result: ChatSessionResolveResult) {
        let resolve = receive(stream).await;
        assert_eq!(resolve.method, RpcMethod::ChatSessionResolve.as_str());
        transport::send_frame(
            stream,
            &ResponseEnvelope::ok(resolve.id, serde_json::to_value(result).unwrap()),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn sends_chat_completion_to_current_daemon_endpoint() {
        let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut stream).await;
            let request = receive(&mut stream).await;
            assert_eq!(request.method, RpcMethod::ChatCompletion.as_str());
            assert_eq!(request.params["profile_name"], "architect");
            let response = ResponseEnvelope::ok(
                request.id,
                serde_json::to_value(ChatCompletionResult {
                    content: "remote answer".into(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 3,
                    telemetry: None,
                })
                .unwrap(),
            );
            transport::send_frame(&mut stream, &response).await.unwrap();
        });
        let backend = DaemonChatBackend::new(
            shared_endpoint(DaemonEndpoint::new("127.0.0.2", port)),
            "architect",
        );

        let response = backend
            .chat(&[ChatMessage::user("question")], Some("fallback"), &[])
            .await
            .unwrap();

        assert_eq!(response.content, "remote answer");
        assert_eq!(response.token_usage, 3);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_chat_without_a_daemon_endpoint() {
        let backend = DaemonChatBackend::new(SharedDaemonEndpoint::default(), "architect");

        let error = backend
            .chat(&[ChatMessage::user("question")], None, &[])
            .await
            .unwrap_err();

        assert!(error.to_string().contains("Not connected to the daemon"));
    }

    /// What the daemon answers a turn's `conversation.get` with.
    #[derive(Clone, Copy, Debug)]
    enum Stored {
        /// The tab's history exactly: one message, "earlier".
        Same,
        /// Another client added a turn.
        Longer,
        /// No record of the conversation.
        Missing,
        /// A daemon from before `conversation.*`.
        OldDaemon,
    }

    /// Start a turn against a fake daemon that stores `stored`; returns the
    /// method the turn started with and its params.
    async fn started_with(stored: Stored, input: TurnInput) -> (String, serde_json::Value) {
        started_in(stored, input, None).await
    }

    async fn started_in(
        stored: Stored,
        input: TurnInput,
        unattended: Option<koteli_protocol::UnattendedMode>,
    ) -> (String, serde_json::Value) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut stream).await;
            loop {
                let request = receive(&mut stream).await;
                if request.method == RpcMethod::ConversationGet.as_str() {
                    let count = match stored {
                        Stored::Same => 1,
                        Stored::Longer => 3,
                        Stored::Missing | Stored::OldDaemon => {
                            let code = match stored {
                                Stored::Missing => ProtocolErrorCode::NotFound,
                                _ => ProtocolErrorCode::MethodNotFound,
                            };
                            transport::send_frame(
                                &mut stream,
                                &ResponseEnvelope::coded_err(request.id, code, "no"),
                            )
                            .await
                            .unwrap();
                            continue;
                        }
                    };
                    let page = koteli_protocol::SessionMessagesResult {
                        summary: koteli_protocol::SessionSummary {
                            session_id: "conversation-1".into(),
                            title: None,
                            created_at: String::new(),
                            updated_at: String::new(),
                            message_count: count,
                            last_outcome: None,
                            retry_available: false,
                            unattended: None,
                            size_bytes: 0,
                            awaiting: None,
                            destructive_allowed: false,
                        },
                        messages: wire_messages(&["earlier"]),
                        offset: 0,
                        failed_turn: None,
                        turns: Vec::new(),
                    };
                    transport::send_frame(
                        &mut stream,
                        &ResponseEnvelope::ok(request.id, serde_json::to_value(page).unwrap()),
                    )
                    .await
                    .unwrap();
                    continue;
                }
                let started = serde_json::json!({
                    "session_id": "s1", "next_cursor": 0, "status": "running"
                });
                transport::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, started))
                    .await
                    .unwrap();
                return (request.method, request.params);
            }
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let request = TurnRequest {
            skill: None,
            unattended,
            ..turn_request(input)
        };
        let params = agent_start_params("build".into(), "/project".into(), request);
        start_turn(&mut client, params).await.unwrap();
        server.await.unwrap()
    }

    /// `/unattended`'s choice travels with the turn however it starts, and
    /// nothing is sent when none was made.
    #[tokio::test]
    async fn a_chosen_unattended_mode_travels_with_a_send_and_an_import() {
        use koteli_protocol::UnattendedMode;
        let fresh = || TurnInput::Fresh(vec![ChatMessage::user("now")]);
        for stored in [Stored::Same, Stored::Missing] {
            let (_, params) = started_in(stored, fresh(), Some(UnattendedMode::Automate)).await;
            assert_eq!(params["unattended"], "automate", "{stored:?}");
            let (_, params) = started_in(stored, fresh(), None).await;
            assert!(params.get("unattended").is_none(), "{stored:?}");
        }
    }

    /// The table of how a turn starts (ADR-0015, I-045 S4a): only its new
    /// messages when the daemon holds the tab's history, else an import.
    #[tokio::test]
    async fn a_turn_sends_only_what_is_new_when_the_daemon_holds_the_history() {
        let fresh = || TurnInput::Fresh(vec![ChatMessage::user("now")]);
        let (method, params) = started_with(Stored::Same, fresh()).await;
        assert_eq!(method, RpcMethod::ConversationSend.as_str());
        assert_eq!(params["messages"][0]["content"], "now");
        assert!(params.get("history").is_none(), "{params}");

        for stored in [Stored::Longer, Stored::Missing, Stored::OldDaemon] {
            let (method, params) = started_with(stored, fresh()).await;
            assert_eq!(method, RpcMethod::ChatAgentStart.as_str(), "{stored:?}");
            assert_eq!(params["history"][0]["content"], "earlier", "{stored:?}");
        }

        // A retry replays exactly what the tab holds.
        let failed = FailedTurn {
            prepared: vec![ChatMessage::user("again")],
            turn_start: 1,
            checkpoint_len: 1,
            retry_allowed: true,
        };
        let (method, _) = started_with(Stored::Same, TurnInput::Retry(failed)).await;
        assert_eq!(method, RpcMethod::ChatAgentStart.as_str());
    }

    #[test]
    fn a_relayed_result_names_its_session_for_undo() {
        let observer = Follower::Observer {
            messages: Vec::new(),
        };
        for follower in [Follower::Owner, observer] {
            let result = turn_result(&follower, Vec::new(), None, "session-7");
            assert_eq!(result.session_id.as_deref(), Some("session-7"));
        }
    }

    #[test]
    fn a_fresh_turn_sends_its_history_apart_from_its_messages() {
        let params = agent_start_params(
            "build".into(),
            "/project".into(),
            turn_request(TurnInput::Fresh(vec![ChatMessage::user("now")])),
        );

        assert_eq!(params.history, wire_messages(&["earlier"]));
        assert_eq!(params.messages, wire_messages(&["now"]));
        assert!(params.retry.is_none());
        assert_eq!(params.profile.as_deref(), Some("build"));
        assert_eq!(params.root, "/project");
        assert_eq!(params.system_prompt.as_deref(), Some("be brief"));
        assert!(params.allow_destructive);
        assert_eq!(params.conversation_id, "conversation-1");
    }

    #[test]
    fn the_chosen_model_and_level_travel_as_start_fields() {
        use koteli_shared::reasoning::ReasoningEffort;

        let mut request = turn_request(TurnInput::Fresh(vec![ChatMessage::user("now")]));
        request.model_profile = Some("powerful".into());
        request.config.reasoning_effort = Some(ReasoningEffort::High);
        let params = agent_start_params("build".into(), "/project".into(), request);

        assert_eq!(params.profile.as_deref(), Some("build"), "the role stays");
        assert_eq!(params.model_profile.as_deref(), Some("powerful"));
        assert_eq!(params.reasoning_effort, Some(ReasoningEffort::High));

        let mut named = turn_request(TurnInput::Fresh(vec![ChatMessage::user("now")]));
        named.model = Some("groq/llama-70b".into());
        let named = agent_start_params("build".into(), "/project".into(), named);
        assert_eq!(named.model.as_deref(), Some("groq/llama-70b"));

        let plain = agent_start_params(
            "build".into(),
            "/project".into(),
            turn_request(TurnInput::Fresh(vec![ChatMessage::user("now")])),
        );
        assert_eq!(plain.model_profile, None);
        assert_eq!(plain.model, None);
        assert_eq!(plain.reasoning_effort, None);
    }

    #[test]
    fn a_retry_sends_the_failed_turn_instead_of_messages() {
        let params = agent_start_params(
            "build".into(),
            "/project".into(),
            turn_request(TurnInput::Retry(FailedTurn::prepared(
                vec![ChatMessage::user("again")],
                1,
            ))),
        );

        assert!(params.messages.is_empty());
        assert_eq!(
            params.retry,
            Some(ChatFailedTurn {
                prepared: wire_messages(&["again"]),
                turn_start: 1,
                checkpoint_len: 1,
                retry_allowed: true,
            })
        );
    }

    #[test]
    fn a_prepared_retry_replays_after_the_current_history() {
        // Failed when the history held three messages; compaction left one.
        let stale = FailedTurn::prepared(vec![ChatMessage::user("again")], 3);
        let checkpoint = FailedTurn {
            prepared: Vec::new(),
            turn_start: 0,
            checkpoint_len: 1,
            retry_allowed: true,
        };

        let anchored = anchor_prepared_retry(stale, 1);
        let kept = anchor_prepared_retry(checkpoint, 1);

        assert_eq!((anchored.turn_start, anchored.checkpoint_len), (1, 1));
        assert_eq!(anchored.prepared, [ChatMessage::user("again")]);
        // A checkpoint names messages inside the history: never rewritten.
        assert_eq!((kept.turn_start, kept.checkpoint_len), (0, 1));
    }

    /// Relay `deltas` through a fresh relay, as a single attachment would.
    async fn forward_agent_deltas(
        deltas: mpsc::Receiver<ChatSessionDelta>,
        events: &mpsc::Sender<ChatEvent>,
        result: oneshot::Sender<AgentTurnResult>,
        follower: Follower,
        confirm: impl Fn(String, oneshot::Receiver<ConfirmationAction>),
    ) {
        let mut relay = DeltaRelay {
            result: Some(result),
            follower,
            next_cursor: 0,
            session_id: "relayed-session".into(),
        };
        relay.relay(deltas, events, &confirm).await;
    }

    /// The request that starts a turn, after answering the turn's check of
    /// the daemon's stored copy with "none stored": these fakes keep no
    /// conversations, so the turn imports its history.
    async fn receive_turn_start(stream: &mut TcpStream) -> RequestEnvelope {
        let request = receive(stream).await;
        if request.method != RpcMethod::ConversationGet.as_str() {
            return request;
        }
        transport::send_frame(
            stream,
            &ResponseEnvelope::coded_err(request.id, ProtocolErrorCode::NotFound, "none stored"),
        )
        .await
        .unwrap();
        receive(stream).await
    }

    /// Answer the start of the owner's turn on the control connection.
    async fn accept_turn_start(listener: &TcpListener) {
        let (mut control, _) = listener.accept().await.unwrap();
        answer_status_probe(&mut control).await;
        let start = receive_turn_start(&mut control).await;
        assert_eq!(start.method, RpcMethod::ChatAgentStart.as_str());
        transport::send_frame(
            &mut control,
            &ResponseEnvelope::ok(
                start.id,
                serde_json::to_value(ChatSessionStartResult {
                    session_id: "turn-session".into(),
                    next_cursor: 0,
                    status: ChatSessionStatus::Running,
                    joined_task: None,
                })
                .unwrap(),
            ),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_dropped_attachment_resumes_where_it_left_off() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            accept_turn_start(&listener).await;
            let (mut first, _) = listener.accept().await.unwrap();
            let attach = receive(&mut first).await;
            send_delta(
                &mut first,
                attach.id,
                delta(
                    0,
                    ChatAgentEvent::Token {
                        text: "first".into(),
                    },
                ),
            )
            .await;
            // The connection drops; the daemon's turn runs on.
            drop(first);

            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            let get = receive(&mut control).await;
            assert_eq!(get.method, RpcMethod::ChatSessionGet.as_str());
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    get.id,
                    serde_json::to_value(ChatSessionResult {
                        session_id: "turn-session".into(),
                        status: ChatSessionStatus::Running,
                        next_cursor: 1,
                        oldest_cursor: 0,
                        result: None,
                        failure: None,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();

            let (mut second, _) = listener.accept().await.unwrap();
            let reattach = receive(&mut second).await;
            assert_eq!(reattach.method, RpcMethod::ChatSessionAttach.as_str());
            assert_eq!(
                reattach.params["cursor"], 1,
                "resume after the last relayed update"
            );
            send_delta(
                &mut second,
                reattach.id,
                delta(
                    1,
                    ChatAgentEvent::Transcript {
                        messages: wire_messages(&["earlier", "write it"]),
                        failed_turn: None,
                    },
                ),
            )
            .await;
            send_delta(&mut second, reattach.id, delta(2, ChatAgentEvent::Done)).await;
            finish_attachment(&mut second, reattach.id).await;
        });
        let launcher = DaemonTurnLauncher::new(shared_endpoint(endpoint), "build", "/project");

        let TurnStream {
            mut events,
            result,
            task,
            run,
        } = launcher.launch(turn_request(TurnInput::Fresh(vec![ChatMessage::user(
            "write it",
        )])));
        let mut seen = Vec::new();
        while let Some(event) =
            tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
                .await
                .unwrap()
        {
            seen.push(event);
        }

        // One token, then the end: no error in between, nothing twice.
        assert!(
            matches!(seen.as_slice(), [ChatEvent::Token(text), ChatEvent::Done] if text == "first"),
            "{seen:?}"
        );
        assert_eq!(result.await.unwrap().messages.len(), 2);
        assert_eq!(run.get().map(String::as_str), Some("turn-session"));
        task.await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_turn_whose_daemon_is_gone_is_reported_lost_after_bounded_reattaches() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let attaches = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let server = tokio::spawn({
            let attaches = attaches.clone();
            async move {
                accept_turn_start(&listener).await;
                // Every later connection closes at once, as a dying daemon's do.
                loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    if let Ok(Some(frame)) = transport::recv_frame(&mut stream).await
                        && frame["method"] == RpcMethod::ChatSessionAttach.as_str()
                    {
                        attaches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            }
        });
        let launcher = DaemonTurnLauncher::new(shared_endpoint(endpoint), "build", "/project");

        let TurnStream {
            mut events,
            result,
            task,
            ..
        } = launcher.launch(turn_request(TurnInput::Fresh(vec![ChatMessage::user(
            "now",
        )])));
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
            .await
            .expect("a lost daemon must end the turn, not hang it");

        assert!(
            matches!(terminal, Some(ChatEvent::Error(_))),
            "{terminal:?}"
        );
        let tries = attaches.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            tries,
            REATTACH_ATTEMPTS + 1,
            "one attach plus every re-attach"
        );
        // No transcript: the model falls back to its pre-turn snapshot.
        assert!(result.await.is_err());
        task.await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn an_observer_attaches_at_the_oldest_retained_update() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            answer_resolve(
                &mut control,
                ChatSessionResolveResult {
                    oldest_cursor: 7,
                    elapsed_ms: Some(83_000),
                    ..resolve_result(
                        "long-turn",
                        ChatSessionStatus::Running,
                        false,
                        CHAT_AGENT_PURPOSE,
                    )
                },
            )
            .await;
            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach = receive(&mut attachment).await;
            assert_eq!(
                attach.params["cursor"], 7,
                "attaching earlier than the replay keeps would be a gap"
            );
            transport::send_frame(
                &mut attachment,
                &ResponseEnvelope::coded_err(
                    attach.id,
                    koteli_protocol::ProtocolErrorCode::Conflict,
                    "chat session interrupted",
                ),
            )
            .await
            .unwrap();
        });

        let observation = observe_live_conversation(
            endpoint,
            LiveLink::default(),
            ChatSessionLedger::default(),
            "conversation".into(),
            0,
            1,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            observation.elapsed,
            Some(std::time::Duration::from_secs(83))
        );
        observation.task.await.unwrap();
        server.await.unwrap();
    }

    /// Run `forward_agent_deltas` over `deltas`, returning what the model saw,
    /// the turn result, and the confirmation ids handed to the callback.
    async fn relay(
        deltas: Vec<ChatSessionDelta>,
        follower: Follower,
    ) -> (
        Vec<ChatEvent>,
        Result<AgentTurnResult, oneshot::error::RecvError>,
        Vec<String>,
    ) {
        let (delta_tx, delta_rx) = mpsc::channel(deltas.len().max(1));
        for delta in deltas {
            delta_tx.send(delta).await.unwrap();
        }
        drop(delta_tx);
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let (result_tx, result_rx) = oneshot::channel();
        let confirmed = std::sync::Mutex::new(Vec::new());

        forward_agent_deltas(delta_rx, &event_tx, result_tx, follower, |id, _answer| {
            confirmed.lock().unwrap().push(id);
        })
        .await;
        drop(event_tx);

        let mut events = Vec::new();
        while let Some(event) = event_rx.recv().await {
            events.push(event);
        }
        (events, result_rx.await, confirmed.into_inner().unwrap())
    }

    #[tokio::test]
    async fn an_owned_turn_relays_its_steps_and_keeps_its_retry() {
        let failed = ChatFailedTurn {
            prepared: wire_messages(&["now"]),
            turn_start: 1,
            checkpoint_len: 1,
            retry_allowed: true,
        };
        let (events, result, confirmed) = relay(
            vec![
                delta(0, ChatAgentEvent::Token { text: "hi".into() }),
                ChatSessionDelta {
                    event: None,
                    content: "a plain completion's text".into(),
                    ..delta(1, ChatAgentEvent::Done)
                },
                delta(
                    2,
                    ChatAgentEvent::Transcript {
                        messages: wire_messages(&["earlier"]),
                        failed_turn: Some(failed),
                    },
                ),
            ],
            Follower::Owner,
        )
        .await;

        // Only agent steps reach the model; the transcript becomes the result.
        assert!(matches!(events.as_slice(), [ChatEvent::Token(text)] if text == "hi"));
        let result = result.expect("a transcript must produce the turn result");
        assert_eq!(result.messages, [ChatMessage::user("earlier")]);
        let retry = result.failed_turn.expect("the owner keeps its retry");
        assert_eq!(retry.prepared, [ChatMessage::user("now")]);
        assert!(confirmed.is_empty());
    }

    #[tokio::test]
    async fn an_observed_failure_keeps_the_prompt_it_showed_and_no_retry() {
        let shown = vec![ChatMessage::user("earlier"), ChatMessage::user("now")];
        let (_, result, _) = relay(
            vec![delta(
                0,
                ChatAgentEvent::Transcript {
                    messages: wire_messages(&["earlier"]),
                    failed_turn: Some(ChatFailedTurn {
                        prepared: wire_messages(&["now"]),
                        turn_start: 1,
                        checkpoint_len: 1,
                        retry_allowed: true,
                    }),
                },
            )],
            Follower::Observer {
                messages: shown.clone(),
            },
        )
        .await;

        let result = result.unwrap();
        assert_eq!(result.messages, shown);
        assert!(result.failed_turn.is_none(), "the owner keeps the retry");
    }

    #[tokio::test]
    async fn a_confirmation_reaches_the_callback_with_its_answer_channel() {
        let (delta_tx, delta_rx) = mpsc::channel(1);
        delta_tx
            .send(delta(
                0,
                ChatAgentEvent::ConfirmRequest {
                    id: "c1".into(),
                    name: "write_file".into(),
                    details: "notes.txt".into(),
                },
            ))
            .await
            .unwrap();
        drop(delta_tx);
        let (event_tx, mut event_rx) = mpsc::channel(4);
        let (result_tx, _result_rx) = oneshot::channel();
        let answers = std::sync::Mutex::new(Vec::new());

        forward_agent_deltas(
            delta_rx,
            &event_tx,
            result_tx,
            Follower::Owner,
            |id, answer| {
                answers.lock().unwrap().push((id, answer));
            },
        )
        .await;
        let Some(ChatEvent::ConfirmRequest { response, .. }) = event_rx.recv().await else {
            panic!("the model must see the confirmation request");
        };
        response.send(ConfirmationAction::Deny).unwrap();

        let (id, answer) = answers.into_inner().unwrap().pop().unwrap();
        assert_eq!(id, "c1");
        assert!(matches!(answer.await.unwrap(), ConfirmationAction::Deny));
    }

    #[tokio::test]
    async fn relaying_keeps_draining_after_the_model_stops_listening() {
        let (delta_tx, delta_rx) = mpsc::channel(1);
        let producer = tokio::spawn(async move {
            for cursor in 0..8 {
                delta_tx
                    .send(delta(
                        cursor,
                        ChatAgentEvent::Token {
                            text: "late".into(),
                        },
                    ))
                    .await
                    .unwrap();
            }
        });
        let (event_tx, event_rx) = mpsc::channel(1);
        drop(event_rx);
        let (result_tx, _result_rx) = oneshot::channel();

        forward_agent_deltas(delta_rx, &event_tx, result_tx, Follower::Owner, |_, _| {}).await;

        producer
            .await
            .expect("every delta must be drained, or the attachment blocks");
    }

    #[tokio::test]
    async fn a_daemon_turn_starts_streams_and_answers_its_confirmation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            let start = receive_turn_start(&mut control).await;
            assert_eq!(start.method, RpcMethod::ChatAgentStart.as_str());
            let params: ChatAgentStartParams = serde_json::from_value(start.params).unwrap();
            assert_eq!(params.history, wire_messages(&["earlier"]));
            assert_eq!(params.messages, wire_messages(&["write it"]));
            assert_eq!(params.profile.as_deref(), Some("build"));
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    start.id,
                    serde_json::to_value(ChatSessionStartResult {
                        session_id: "turn-session".into(),
                        next_cursor: 0,
                        status: ChatSessionStatus::Running,
                        joined_task: None,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();

            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach = receive(&mut attachment).await;
            assert_eq!(attach.method, RpcMethod::ChatSessionAttach.as_str());
            send_delta(
                &mut attachment,
                attach.id,
                delta(
                    0,
                    ChatAgentEvent::ConfirmRequest {
                        id: "c1".into(),
                        name: "write_file".into(),
                        details: "notes.txt".into(),
                    },
                ),
            )
            .await;

            // The answer arrives on its own connection while the stream waits.
            let (mut confirmation, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut confirmation).await;
            let confirm = receive(&mut confirmation).await;
            assert_eq!(confirm.method, RpcMethod::ChatAgentConfirm.as_str());
            let answer: ChatAgentConfirmParams = serde_json::from_value(confirm.params).unwrap();
            assert_eq!(answer.session_id, "turn-session");
            assert_eq!(answer.confirmation_id, "c1");
            assert_eq!(answer.action, ChatConfirmationAction::AllowOnce);
            transport::send_frame(
                &mut confirmation,
                &ResponseEnvelope::ok(
                    confirm.id,
                    serde_json::to_value(ChatAgentConfirmResult { delivered: true }).unwrap(),
                ),
            )
            .await
            .unwrap();

            send_delta(
                &mut attachment,
                attach.id,
                delta(
                    1,
                    ChatAgentEvent::Transcript {
                        messages: wire_messages(&["earlier", "write it"]),
                        failed_turn: None,
                    },
                ),
            )
            .await;
            send_delta(&mut attachment, attach.id, delta(2, ChatAgentEvent::Done)).await;
            finish_attachment(&mut attachment, attach.id).await;
        });
        let shared = shared_endpoint(endpoint);
        let launcher = DaemonTurnLauncher::new(shared.clone(), "build", "/project");

        let TurnStream {
            mut events,
            result,
            task,
            ..
        } = launcher.launch(TurnRequest {
            skill: None,
            conversation_id: "conversation".into(),
            ..turn_request(TurnInput::Fresh(vec![ChatMessage::user("write it")]))
        });
        let within = std::time::Duration::from_secs(5);
        let Some(ChatEvent::ConfirmRequest { id, response, .. }) =
            tokio::time::timeout(within, events.recv()).await.unwrap()
        else {
            panic!("the turn must ask before writing");
        };
        assert_eq!(id, "c1");
        response.send(ConfirmationAction::AllowOnce).unwrap();
        let terminal = tokio::time::timeout(within, events.recv()).await.unwrap();

        assert!(matches!(terminal, Some(ChatEvent::Done)));
        let result = result.await.expect("the transcript is the turn's result");
        assert_eq!(result.messages.len(), 2);
        assert!(result.failed_turn.is_none());
        // This tab renders the turn itself, so the live monitor must skip it.
        assert!(
            shared
                .sessions()
                .is_accounted("conversation", "turn-session")
        );
        task.await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_turn_without_a_daemon_fails_and_leaves_the_prompt_retryable() {
        let launcher = DaemonTurnLauncher::new(SharedDaemonEndpoint::default(), "build", "/p");

        let TurnStream {
            mut events,
            result,
            task,
            ..
        } = launcher.launch(turn_request(TurnInput::Fresh(vec![ChatMessage::user(
            "now",
        )])));

        let Some(ChatEvent::Error(error)) = events.recv().await else {
            panic!("an unreachable daemon must fail the turn");
        };
        assert!(error.to_string().contains("Not connected to the daemon"));
        // No result: the model falls back to its pre-turn snapshot and retry.
        assert!(result.await.is_err());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn second_tui_observes_an_agent_turn_resolved_from_its_conversation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            let early_resolve = receive(&mut control).await;
            assert_eq!(early_resolve.method, RpcMethod::ChatSessionResolve.as_str());
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::coded_err(
                    early_resolve.id,
                    koteli_protocol::ProtocolErrorCode::NotFound,
                    "binding is not registered yet",
                ),
            )
            .await
            .unwrap();
            answer_resolve(
                &mut control,
                resolve_result(
                    "turn-session",
                    ChatSessionStatus::Running,
                    false,
                    CHAT_AGENT_PURPOSE,
                ),
            )
            .await;

            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach = receive(&mut attachment).await;
            assert_eq!(attach.method, RpcMethod::ChatSessionAttach.as_str());
            send_delta(
                &mut attachment,
                attach.id,
                delta(
                    0,
                    ChatAgentEvent::Token {
                        text: "live answer".into(),
                    },
                ),
            )
            .await;
            let mut answered = wire_messages(&["question"]);
            answered.push(koteli_protocol::ChatMessage::assistant("live answer"));
            send_delta(
                &mut attachment,
                attach.id,
                delta(
                    1,
                    ChatAgentEvent::Transcript {
                        messages: answered,
                        failed_turn: None,
                    },
                ),
            )
            .await;
            send_delta(&mut attachment, attach.id, delta(2, ChatAgentEvent::Done)).await;
            finish_attachment(&mut attachment, attach.id).await;
        });

        let LiveChatObservation {
            mut event_rx,
            result_rx,
            task,
            initial_messages,
            ..
        } = observe_live_conversation(
            endpoint,
            LiveLink::default(),
            ChatSessionLedger::default(),
            "conversation".into(),
            0,
            20,
        )
        .await
        .unwrap()
        .unwrap();
        let mut saw_live_answer = false;
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(5), event_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                ChatEvent::Token(text) => saw_live_answer |= text == "live answer",
                ChatEvent::Done => break,
                _ => {}
            }
        }

        assert!(saw_live_answer);
        assert_eq!(initial_messages, [ChatMessage::user("question")]);
        let result = result_rx.await.unwrap();
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[1].content, "live answer");
        task.await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn cancelled_observation_surfaces_interrupted_error_not_done() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            answer_resolve(
                &mut control,
                resolve_result(
                    "cancelled-turn",
                    ChatSessionStatus::Running,
                    false,
                    CHAT_AGENT_PURPOSE,
                ),
            )
            .await;
            // The attach then fails because the session was cancelled.
            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach = receive(&mut attachment).await;
            transport::send_frame(
                &mut attachment,
                &ResponseEnvelope::coded_err(
                    attach.id,
                    koteli_protocol::ProtocolErrorCode::Conflict,
                    "chat session interrupted",
                ),
            )
            .await
            .unwrap();
        });

        let LiveChatObservation {
            mut event_rx,
            result_rx,
            task,
            ..
        } = observe_live_conversation(
            endpoint,
            LiveLink::default(),
            ChatSessionLedger::default(),
            "conversation".into(),
            0,
            1,
        )
        .await
        .unwrap()
        .unwrap();
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(5), event_rx.recv())
            .await
            .unwrap();

        // A cancelled observation must not masquerade as a success footer.
        let Some(ChatEvent::Error(error)) = terminal else {
            panic!("a cancelled observation must end in an error, got {terminal:?}");
        };
        assert!(crate::model::chat::is_interruption_message(
            &error.to_string()
        ));
        // Nothing to adopt: the tab keeps showing what it attached with.
        assert!(result_rx.await.is_err());
        task.await.unwrap();
        server.await.unwrap();
    }

    #[test]
    fn interrupted_error_detects_user_cancellation_failure() {
        let chat = ClientError::Chat(Box::new(koteli_protocol::ChatFailure::invalid(
            "chat session interrupted",
        )));
        assert!(is_interrupted_error(&chat));
    }

    #[test]
    fn interrupted_error_ignores_unrelated_failures() {
        let chat = ClientError::Chat(Box::new(koteli_protocol::ChatFailure::invalid(
            "upstream provider refused",
        )));
        assert!(!is_interrupted_error(&chat));
        let network = ClientError::Daemon {
            code: None,
            message: "connection reset".to_string(),
        };
        assert!(!is_interrupted_error(&network));
    }

    /// Resolve once against a fake daemon answering with `result`.
    async fn observe_once(
        result: ChatSessionResolveResult,
        ledger: ChatSessionLedger,
    ) -> Option<LiveChatObservation> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            answer_resolve(&mut control, result).await;
        });
        let observation = observe_live_conversation(
            endpoint,
            LiveLink::default(),
            ledger,
            "conversation".into(),
            0,
            1,
        )
        .await
        .unwrap();
        server.await.unwrap();
        observation
    }

    /// T-512: an idle TUI looks once a second, and logged in to the daemon
    /// each time; a daemon started again is still reached.
    #[tokio::test]
    async fn looks_for_a_live_turn_share_one_connection_until_it_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let own = || {
            resolve_result(
                "own-session",
                ChatSessionStatus::Failed,
                false,
                CHAT_AGENT_PURPOSE,
            )
        };
        let server = tokio::spawn(async move {
            for looks in [3, 1] {
                let (mut control, _) = listener.accept().await.unwrap();
                answer_status_probe(&mut control).await;
                for _ in 0..looks {
                    answer_resolve(&mut control, own()).await;
                }
            }
        });
        let ledger = ChatSessionLedger::default();
        ledger.record("conversation", "own-session");
        let link = LiveLink::default();

        for look in 0..4 {
            let seen = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                observe_live_conversation(
                    endpoint.clone(),
                    link.clone(),
                    ledger.clone(),
                    "conversation".into(),
                    0,
                    1,
                ),
            )
            .await
            .unwrap_or_else(|_| panic!("look {look} had no answer on the kept connection"))
            .unwrap();
            assert!(seen.is_none());
        }
        server.await.unwrap();

        let elsewhere = DaemonEndpoint::loopback(endpoint.port ^ 1);
        assert!(link.take(&elsewhere).is_none(), "another daemon's");
    }

    #[tokio::test]
    async fn observer_never_replays_sessions_this_process_accounted_for() {
        let ledger = ChatSessionLedger::default();
        ledger.record("conversation", "own-session");

        // The newest session is the dead one of this TUI's own interrupted
        // turn: failed, with more history than the tab.
        let observation = observe_once(
            resolve_result(
                "own-session",
                ChatSessionStatus::Failed,
                false,
                CHAT_AGENT_PURPOSE,
            ),
            ledger,
        )
        .await;

        assert!(observation.is_none(), "own session must not be re-observed");
    }

    #[tokio::test]
    async fn observer_skips_finished_sessions_of_a_stopped_conversation() {
        // Another TUI's turn was stopped; its owner recorded the marker.
        let observation = observe_once(
            resolve_result(
                "stopped-session",
                ChatSessionStatus::Completed,
                true,
                CHAT_AGENT_PURPOSE,
            ),
            ChatSessionLedger::default(),
        )
        .await;

        assert!(observation.is_none());
    }

    #[tokio::test]
    async fn observer_ignores_sessions_that_are_not_agent_turns() {
        // A plain completion bound to the conversation (compaction, or an
        // older client's provider call) is not a turn to follow.
        let observation = observe_once(
            resolve_result("provider-call", ChatSessionStatus::Running, false, "chat"),
            ChatSessionLedger::default(),
        )
        .await;

        assert!(observation.is_none());
    }

    #[tokio::test]
    async fn followed_sessions_are_recorded_as_accounted() {
        let ledger = ChatSessionLedger::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            answer_resolve(
                &mut control,
                resolve_result(
                    "followed",
                    ChatSessionStatus::Running,
                    false,
                    CHAT_AGENT_PURPOSE,
                ),
            )
            .await;
            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach = receive(&mut attachment).await;
            transport::send_frame(
                &mut attachment,
                &ResponseEnvelope::coded_err(
                    attach.id,
                    koteli_protocol::ProtocolErrorCode::Conflict,
                    "chat session interrupted",
                ),
            )
            .await
            .unwrap();
        });

        let observation = observe_live_conversation(
            endpoint,
            LiveLink::default(),
            ledger.clone(),
            "conversation".into(),
            1,
            1,
        )
        .await
        .unwrap()
        .unwrap();
        observation.task.await.unwrap();
        server.await.unwrap();

        assert!(ledger.is_accounted("conversation", "followed"));
    }
}
