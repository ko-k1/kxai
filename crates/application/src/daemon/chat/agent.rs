//! Daemon-owned conversational agent turns.
//!
//! WHY: a client used to own the tool loop, so closing it abandoned the turn
//! mid-way — after a write, before the commit. Running the loop here makes the
//! daemon the single owner of tool execution, and reuses the session replay so
//! a reconnecting client sees every step it missed.

use crate::daemon::ChatApprovals;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use koteli_agents::SeenFiles;
use koteli_core::chat::{
    CHAT_STREAM_CHANNEL_CAPACITY, ChatConfig, ConfirmationAction, ConversationalAgent, FailedTurn,
};
use koteli_core::tool::{ChatMessage, ChatRole};
use koteli_infrastructure::model::SamplingChatBackend;
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentEvent, ChatAgentStartParams,
    ChatCompletionResult,
};
use koteli_shared::event::{
    DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, SecurityDecision,
};
use tokio::sync::{Mutex, mpsc, oneshot};

use super::coding_task::{DelegatedWork, GATE_CONFIRMATION, ProgressSink};
use super::session::ChatSession;
use super::session_store::{TurnEnd, TurnRecorder};
use super::usage::ChatUsageTotals;
use crate::protocol_conversion::{
    chat_agent_event_from_core, chat_failure_from_core, chat_message_from_core,
    confirmation_action_to_core, failed_turn_from_core,
};
use koteli_core::human_question::ASK_HUMAN_TOOL;
use koteli_protocol::UnattendedMode;
use tracing::warn;

use super::unattended::{PromptTimings, Unattended, prompt_expiry};

/// Confirmation replies parked while a client decides, keyed by session and
/// confirmation id.
///
/// WHY: the core agent waits on a `oneshot::Sender` that cannot be serialized.
/// It stays here; the client answers by id. Dropping an entry denies the call,
/// which is the safe default when a turn ends with a question outstanding.
pub(super) type PendingConfirmations =
    Arc<Mutex<HashMap<(String, String), oneshot::Sender<ConfirmationAction>>>>;

/// How long a parked confirmation waits before it is denied.
///
/// WHY: the core agent blocks on the reply channel. Without an expiry, a
/// client that asks for a destructive tool and then vanishes pins the turn's
/// task and its open workspace transaction forever. Denying on expiry ends
/// the turn the same way an explicit refusal would.
pub(super) const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(300);

impl From<Duration> for PromptTimings {
    /// One timeout whether or not a client is attached (tests).
    fn from(timeout: Duration) -> Self {
        Self {
            attached: timeout,
            unattended: timeout,
        }
    }
}

/// What one agent turn runs.
pub(super) enum AgentTurnInput {
    /// New messages appended to the history.
    Fresh(Vec<ChatMessage>),
    /// A turn that failed earlier, replayed against the same history.
    Retry(FailedTurn),
}

/// The conversation a turn continues.
pub(super) struct TurnHistory {
    pub(super) messages: Vec<ChatMessage>,
    pub(super) conversation_id: String,
    pub(super) previous_manifest: Option<koteli_shared::context::ContextManifest>,
}

/// Everything one agent turn needs, resolved before the task is spawned so a
/// configuration error fails the RPC instead of the session.
pub(super) struct PreparedAgentTurn {
    pub(super) agent: ConversationalAgent,
    pub(super) input: AgentTurnInput,
    /// Set once work this turn delegated may have been committed.
    pub(super) delegated: DelegatedWork,
    /// Where `run_coding_task` streams progress while it waits. Filled with
    /// the turn's event channel in `run_turn`; empty when nothing listens.
    progress: ProgressSink,
    /// Where the turn's provider calls are counted, and under which model.
    usage: ChatUsageTotals,
    model: String,
    /// Where the turn's conversation is stored; `None` keeps no record (an
    /// imported conversation whose id cannot name a file).
    recorder: Option<TurnRecorder>,
    /// What the turn's file tools saw, stored with its end.
    seen: SeenFiles,
    /// What the turn's prompts do while no client can answer them, and
    /// where its mode is published for the coding-task approvals.
    unattended: Option<(UnattendedMode, Unattended)>,
    /// Asked for the gates parked for this turn's conversation before its
    /// model runs (ADR-0017 Decision 3).
    parked_gates: Option<ChatApprovals>,
    /// Where this turn's own messages start, when the router scoped it
    /// ephemeral: they are marked so when it ends (I-074 S3).
    ephemeral_from: Option<usize>,
}

impl PreparedAgentTurn {
    /// Build the agent, seeded with `history`, around its workspace tools.
    ///
    /// `guidance`, the project's instructions, goes ahead of the conversation
    /// on every model call of the turn, when there are any.
    #[cfg(test)]
    pub(super) fn new(
        backend: Arc<dyn koteli_core::model::SamplingBackend>,
        tools: koteli_core::tool::AgentToolRuntime,
        config: ChatConfig,
        history: TurnHistory,
        input: AgentTurnInput,
        guidance: Option<ChatMessage>,
    ) -> Self {
        Self::new_guided(
            backend,
            tools,
            config,
            history,
            input,
            guidance.into_iter().collect(),
        )
    }

    /// [`Self::new`] with several guidance messages, in order: the project's
    /// instructions, then the router's note (I-056 S5).
    pub(super) fn new_guided(
        backend: Arc<dyn koteli_core::model::SamplingBackend>,
        tools: koteli_core::tool::AgentToolRuntime,
        config: ChatConfig,
        history: TurnHistory,
        input: AgentTurnInput,
        guidance: Vec<ChatMessage>,
    ) -> Self {
        let mut backend: Arc<dyn koteli_core::chat::ChatBackend> =
            Arc::new(SamplingChatBackend(backend));
        // WHY in order: each guided backend puts its message ahead of what it
        // is given and hands that inward, so the innermost one wrapped (the
        // first) ends up first.
        for message in guidance {
            backend = Arc::new(super::instructions::GuidedChatBackend::new(
                backend, message,
            ));
        }
        // WHY outermost: the history is filtered before the guidance goes
        // ahead of it, and guidance is never marked (I-074 S3).
        backend = Arc::new(super::scopes::ScopedChatBackend::new(backend));
        Self::with_chat_backend(backend, tools, config, history, input)
    }

    fn with_chat_backend(
        backend: Arc<dyn koteli_core::chat::ChatBackend>,
        tools: koteli_core::tool::AgentToolRuntime,
        config: ChatConfig,
        history: TurnHistory,
        input: AgentTurnInput,
    ) -> Self {
        let mut agent = ConversationalAgent::with_runtime(backend, tools, config);
        // WHY: seeding the history, rather than prepending it to the turn,
        // puts the transaction boundary at this turn: a failure rolls back
        // only what this turn added.
        agent.conversation.messages = history.messages;
        agent.conversation.request_context.conversation_id = Some(history.conversation_id);
        agent.conversation.request_context.previous_manifest = history.previous_manifest;
        Self {
            agent,
            input,
            delegated: DelegatedWork::default(),
            progress: ProgressSink::default(),
            usage: ChatUsageTotals::default(),
            model: String::new(),
            recorder: None,
            seen: SeenFiles::default(),
            unattended: None,
            parked_gates: None,
            ephemeral_from: None,
        }
    }

    /// Mark this turn's messages ephemeral when it ends (I-074 S3).
    pub(super) fn ephemeral(self, ephemeral: bool) -> Self {
        let from = self.agent.conversation.messages.len();
        Self {
            ephemeral_from: ephemeral.then_some(from),
            ..self
        }
    }

    /// Ask the gates `approvals` parked for this conversation first.
    pub(super) fn with_parked_gates(self, approvals: Option<ChatApprovals>) -> Self {
        Self {
            parked_gates: approvals,
            ..self
        }
    }

    /// What stops this turn and keeps its work (I-092, D33).
    pub(super) fn stop_handle(&self) -> koteli_core::chat::TurnStop {
        self.agent.stop_handle()
    }

    pub(super) fn progress_handle(&self) -> koteli_core::chat::TurnProgress {
        self.agent.progress_handle()
    }

    /// Where a message sent into this turn waits to join it.
    pub(super) fn inbox_handle(&self) -> koteli_core::chat::TurnInbox {
        self.agent.inbox_handle()
    }

    /// Track the work this turn's `run_coding_task` delegates.
    pub(super) fn with_delegated_work(self, delegated: DelegatedWork) -> Self {
        Self { delegated, ..self }
    }

    /// Stream `run_coding_task` progress into the turn's event channel.
    /// Count what the turn's tools add to `spend`, its agents' model calls,
    /// in the turn's usage (I-091 S6).
    pub(super) fn with_tool_spend(mut self, spend: Arc<koteli_core::tool_loop::ToolSpend>) -> Self {
        self.agent = self.agent.with_tool_spend(spend);
        self
    }

    pub(super) fn with_progress_sink(self, progress: ProgressSink) -> Self {
        Self { progress, ..self }
    }

    /// Run destructive tools unasked: the session keeps an "allow for this
    /// session" the human gave in an earlier turn.
    pub(super) fn allowing_destructive(mut self) -> Self {
        self.agent.config.allow_destructive = true;
        self
    }

    /// Store the turn's conversation through `recorder`.
    pub(super) fn with_recorder(self, recorder: Option<TurnRecorder>) -> Self {
        Self { recorder, ..self }
    }

    /// Store what the turn's file tools note in `seen` with its end.
    pub(super) fn with_seen_files(self, seen: SeenFiles) -> Self {
        Self { seen, ..self }
    }

    /// Run the turn in `mode`, published in `unattended` while it runs.
    pub(super) fn with_unattended(self, mode: UnattendedMode, unattended: Unattended) -> Self {
        Self {
            unattended: Some((mode, unattended)),
            ..self
        }
    }

    /// Count the turn's provider calls into `usage` under `model`.
    pub(super) fn with_usage(self, usage: ChatUsageTotals, model: String) -> Self {
        Self {
            usage,
            model,
            ..self
        }
    }
}

/// Run one prepared turn to completion, publishing every step to `session`.
///
/// Returns nothing: the outcome is recorded on the session, so a client that
/// attaches after the turn ends still observes it.
pub(super) async fn run_turn(
    prepared: PreparedAgentTurn,
    session: Arc<ChatSession>,
    pending: PendingConfirmations,
    timings: impl Into<PromptTimings>,
) {
    let timings = timings.into();
    let PreparedAgentTurn {
        mut agent,
        input,
        delegated,
        progress,
        usage,
        model,
        recorder,
        seen,
        unattended,
        parked_gates,
        ephemeral_from,
    } = prepared;
    let automate = matches!(unattended, Some((UnattendedMode::Automate, _)));
    // WHY held for the whole turn: the merge gate and a worker's question
    // are asked from the delegation, which reads the mode from here.
    let conversation_id = agent
        .conversation
        .request_context
        .conversation_id
        .clone()
        .unwrap_or_default();
    let _running_mode = unattended
        .as_ref()
        .map(|(mode, registry)| registry.register(&conversation_id, *mode));
    let (event_tx, mut event_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
    // Publish the channel before the turn starts: a delegation tool built for
    // this turn reads the sink the moment its call runs.
    progress.set(event_tx.clone()).await;
    if agent.config.allow_destructive {
        progress.allow_session();
    }

    let forward = {
        let session = session.clone();
        let pending = pending.clone();
        let recorder = recorder.clone();
        let progress = progress.clone();
        async move {
            // WHY once, at the first tool call: from then on the turn may
            // have had side effects, so a cancel or a daemon stop must not
            // offer to replay it. A turn that only talked stays replayable.
            let mut replay_marked = false;
            // WHY announced on the bus: the confirmation itself reaches only
            // the clients attached to this turn, while every client's root
            // card should say the session waits for a human (ADR-0012).
            let mut awaiting = false;
            while let Some(event) = event_rx.recv().await {
                if let koteli_core::chat::ChatEvent::LlmCallCompleted(telemetry) = &event {
                    usage.record(&model, &telemetry.usage);
                }
                let (wire, response) = chat_agent_event_from_core(event);
                // Held back and published after the transcript; see below.
                if matches!(wire, ChatAgentEvent::Done) {
                    continue;
                }
                // Park the reply channel *before* publishing, so a client that
                // answers the instant it sees the request finds it waiting.
                if let (ChatAgentEvent::ConfirmRequest { id, name, .. }, Some(response)) =
                    (&wire, response)
                {
                    // WHY answered here in `automate`: nobody is expected
                    // to answer, and the turn only has the tools its profile
                    // grants, so allowing the call never widens them. The
                    // gate and worker questions are decided where they are
                    // asked (`ChatApprovals`), and never reach this point.
                    if automate && name != GATE_CONFIRMATION && name != ASK_HUMAN_TOOL {
                        session.announce_decision(automated_decision(name)).await;
                        if response.send(ConfirmationAction::AllowOnce).is_err() {
                            warn!(turn = %session.id, tool = %name, "the turn stopped before automation answered");
                        }
                        // WHY published though no client saw the prompt: a
                        // client that attaches later sees what automation
                        // decided for it (ADR-0015 Decision 4).
                        session
                            .publish_event(ChatAgentEvent::PromptResolved {
                                id: id.clone(),
                                name: name.clone(),
                                answer: Some(koteli_protocol::ChatConfirmationAction::AllowOnce),
                                by_client: Some(koteli_protocol::BY_AUTOMATION.to_owned()),
                            })
                            .await;
                        continue;
                    }
                    // WHY: the human allowed the session's destructive calls
                    // in an answer to one of this turn's change agents,
                    // which the turn's own loop never saw (ADR-0024
                    // Decision 4).
                    if name != GATE_CONFIRMATION
                        && name != ASK_HUMAN_TOOL
                        && progress.session_allowed()
                    {
                        session
                            .announce_decision(session_allowed_decision(name))
                            .await;
                        if response.send(ConfirmationAction::AllowSession).is_err() {
                            warn!(turn = %session.id, tool = %name, "the turn stopped before its session allow answered");
                        }
                        continue;
                    }
                    let key = (session.id.clone(), id.clone());
                    // WHY not the gate's question: the merge gate records
                    // its own decision, with the task it is about. Nor a
                    // worker's question: answering it grants nothing, so it
                    // is no security decision; the attempt records it.
                    let response = if name == GATE_CONFIRMATION || name == ASK_HUMAN_TOOL {
                        response
                    } else {
                        park_recorded(
                            session.clone(),
                            name.clone(),
                            response,
                            recorder.clone(),
                            progress.clone(),
                        )
                    };
                    pending.lock().await.insert(key.clone(), response);
                    expire_confirmation(
                        pending.clone(),
                        key,
                        session.clone(),
                        name.clone(),
                        timings,
                    );
                }
                if !replay_marked
                    && matches!(wire, ChatAgentEvent::ToolCallMade { .. })
                    && let Some(recorder) = &recorder
                {
                    recorder.mark_retry_uncertain().await;
                    replay_marked = true;
                }
                // WHY kept with the replay: a daemon stopped mid-turn
                // leaves the turn replayable, and the replay must say what
                // joined it, not only what started it.
                if let (ChatAgentEvent::MessageJoined { messages, .. }, Some(recorder)) =
                    (&wire, &recorder)
                {
                    recorder.join_running_turn(messages.clone()).await;
                }
                match &wire {
                    ChatAgentEvent::ConfirmRequest { name, .. } => {
                        session.announce_awaiting(Some(name.clone())).await;
                        awaiting = true;
                    }
                    // The parked call ran, was denied, or expired: its
                    // result is the turn's next tool outcome.
                    ChatAgentEvent::ToolSuccess { .. } | ChatAgentEvent::ToolError { .. }
                        if awaiting =>
                    {
                        session.announce_awaiting(None).await;
                        awaiting = false;
                    }
                    _ => {}
                }
                session.publish_event(wire).await;
            }
        }
    };

    let turn = async {
        // WHY first, and inside the joined future: the forwarder below must
        // run to carry the question to the clients, and the human answers a
        // waiting task before the model takes this turn's message.
        if let Some(approvals) = &parked_gates {
            approvals.ask_parked(&conversation_id, &progress).await;
        }
        let outcome = match input {
            AgentTurnInput::Fresh(messages) => {
                agent.process_prepared_turn(messages, event_tx).await
            }
            AgentTurnInput::Retry(failed) => {
                agent.restore_failed_turn(failed);
                agent.retry_failed_turn(event_tx).await
            }
        };
        // Release the delegation progress sender before joining the
        // forwarder: its retained clone would otherwise keep the event
        // channel open and the join below would never complete.
        progress.clear().await;
        outcome
    };
    let (outcome, ()) = tokio::join!(turn, forward);

    // Drop any question the turn left unanswered: its sender is dead weight,
    // and keeping it would leak one entry per abandoned confirmation.
    forget_session(&pending, &session.id).await;

    // WHY: a delegated change is committed by the task pipeline, outside this
    // turn's transaction, so the rollback of a failed turn leaves it in the
    // workspace. Replaying the turn would run that work a second time.
    if delegated.committed() {
        agent.mark_retry_uncertain();
    }

    // INVARIANT: the transcript precedes `Done` and the terminal state, so a
    // client that sees the turn end already holds the history to continue
    // from — the rolled-back one, with its retry, when the turn failed.
    if let Some(from) = ephemeral_from {
        super::scopes::mark(&mut agent.conversation.messages, from);
    }
    let messages: Vec<koteli_protocol::ChatMessage> = agent
        .conversation
        .messages
        .iter()
        .cloned()
        .map(chat_message_from_core)
        .collect();
    let mut failed_turn = agent.take_failed_turn().map(failed_turn_from_core);
    if let Some(failed) = &mut failed_turn {
        super::unfinished::without_note(&mut failed.prepared);
    }
    // WHY stored before the transcript is published: a client that sees the
    // turn end and reads the conversation must find this turn in it.
    let stopped = agent.was_stopped();
    if let Some(recorder) = &recorder {
        let seen_files = if outcome.is_ok() {
            seen.after_a_turn()
        } else {
            seen.after_a_stop()
        };
        let outcome = if outcome.is_ok() {
            koteli_protocol::SessionOutcome::Completed
        } else if stopped && session.stopping_for_shutdown() {
            // The daemon's stop stopped it (I-092, D34): its kept work is
            // stored, the turn listed as one the daemon interrupted.
            koteli_protocol::SessionOutcome::Interrupted
        } else if stopped {
            // An interrupt asked it to stop (I-092, D33): its kept work and
            // conversation are stored, the turn listed as a cancel.
            koteli_protocol::SessionOutcome::Cancelled
        } else {
            koteli_protocol::SessionOutcome::Failed
        };
        recorder
            .finish(TurnEnd {
                messages: messages.clone(),
                failed_turn: failed_turn.clone(),
                outcome,
                previous_manifest: agent.conversation.request_context.previous_manifest.clone(),
                seen_files,
            })
            .await;
    }
    session
        .publish_event(ChatAgentEvent::Transcript {
            messages,
            failed_turn,
        })
        .await;
    let terminal = match outcome {
        Ok(()) => {
            session.publish_event(ChatAgentEvent::Done).await;
            Ok(final_result(&agent))
        }
        Err(failure) => Err(chat_failure_from_core(failure)),
    };
    if stopped {
        session.finish_interrupted(terminal).await;
    } else {
        session.finish(terminal).await;
    }
}

/// Drop every confirmation `session_id` left parked.
///
/// Dropping a sender denies its call, so this is safe on any path that ends a
/// turn — normal completion or an interrupt that aborted the task mid-wait.
pub(super) async fn forget_session(pending: &PendingConfirmations, session_id: &str) {
    pending
        .lock()
        .await
        .retain(|(parked_session, _), _| parked_session != session_id);
}

/// Deny one confirmation if no client answers it in time.
///
/// Removing the entry drops its sender, which the core agent reads as a
/// refusal. A confirmation answered first leaves nothing to remove.
/// Deny a parked confirmation once nobody answered it in time: 300 s from
/// a client attaching, or the unattended wait while none is.
///
/// An expired prompt is published as unanswered, so every client closes it.
fn expire_confirmation(
    pending: PendingConfirmations,
    key: (String, String),
    session: Arc<ChatSession>,
    name: String,
    timings: PromptTimings,
) {
    tokio::spawn(async move {
        prompt_expiry(session.attachments(), timings).await;
        // WHY only when still parked: an answer already resolved it, and
        // published that itself.
        let expired = pending.lock().await.remove(&key).is_some();
        if expired {
            session.announce_awaiting(None).await;
            session
                .publish_event(ChatAgentEvent::PromptResolved {
                    id: key.1,
                    name,
                    answer: None,
                    by_client: None,
                })
                .await;
        }
    });
}

/// The record of a confirmation automation answered: allowed by policy.
/// The decision an allow the session's human gave earlier in the turn made
/// for `tool`, which nobody was asked about again.
fn session_allowed_decision(tool: &str) -> SecurityDecision {
    SecurityDecision::new(
        DecisionOutcome::Allowed,
        DecisionPoint::Confirmation,
        DecidedBy::Policy,
        tool,
        DecisionAction::AllowSession,
    )
}

fn automated_decision(tool: &str) -> SecurityDecision {
    SecurityDecision::new(
        DecisionOutcome::Allowed,
        DecisionPoint::Confirmation,
        DecidedBy::Policy,
        tool,
        DecisionAction::AllowOnce,
    )
}

/// Summarize a finished turn as the same result a bare completion returns.
///
/// WHY: attachments share one terminal value, and a client that joins late
/// reads the turn's answer from it rather than replaying every token.
fn final_result(agent: &ConversationalAgent) -> ChatCompletionResult {
    let last = agent
        .conversation
        .messages
        .iter()
        .rev()
        .find(|message| message.role == ChatRole::Assistant);
    ChatCompletionResult {
        content: last
            .map(|message| message.content.clone())
            .unwrap_or_default(),
        reasoning: last
            .map(|message| message.reasoning.clone())
            .unwrap_or_default(),
        reasoning_signature: None,
        provider_state: None,
        tool_calls: Vec::new(),
        token_usage: agent.token_usage,
        telemetry: None,
    }
}

/// A reply channel that records the answer to a confirmation of `tool`, or
/// its absence, before passing it on to `response`.
///
/// INVARIANT: the decision is published before the turn sees the answer, so
/// the trail never shows a tool running ahead of the allow that let it.
/// Dropping the returned sender (expiry, a stopped turn) drops `response`,
/// which the turn reads as a denial, as before.
fn park_recorded(
    session: Arc<ChatSession>,
    tool: String,
    response: oneshot::Sender<ConfirmationAction>,
    recorder: Option<TurnRecorder>,
    progress: ProgressSink,
) -> oneshot::Sender<ConfirmationAction> {
    let (parked, answered) = oneshot::channel();
    tokio::spawn(async move {
        let answer = answered.await.ok();
        session
            .announce_decision(confirmation_decision(&tool, answer.as_ref()))
            .await;
        // WHY kept before the turn sees the answer: the session's next turn,
        // in any client, must find the allow the human just gave. A turn
        // with no record (no session to keep it in) keeps it for itself only.
        if matches!(answer, Some(ConfirmationAction::AllowSession)) {
            // WHY before the answer goes on: a change agent asking next
            // must find the allow (ADR-0024 Decision 4).
            progress.allow_session();
            if let Some(recorder) = &recorder {
                recorder.allow_destructive().await;
            }
        }
        if let Some(answer) = answer {
            let _ = response.send(answer);
        }
    });
    parked
}

/// The decision a confirmation of `tool` made: the human's `answer`, or, with
/// none, the denial an unanswered question becomes.
fn confirmation_decision(tool: &str, answer: Option<&ConfirmationAction>) -> SecurityDecision {
    let (outcome, by, action) = match answer {
        Some(ConfirmationAction::AllowOnce) => (
            DecisionOutcome::Allowed,
            DecidedBy::Human,
            DecisionAction::AllowOnce,
        ),
        Some(ConfirmationAction::AllowSession) => (
            DecisionOutcome::Allowed,
            DecidedBy::Human,
            DecisionAction::AllowSession,
        ),
        Some(ConfirmationAction::AllowDir) => (
            DecisionOutcome::Allowed,
            DecidedBy::Human,
            DecisionAction::AllowDir,
        ),
        // WHY no message: what the human told the agent is conversation, not
        // a reason, and may hold anything.
        Some(ConfirmationAction::AskAgent(_)) => (
            DecisionOutcome::Denied,
            DecidedBy::Human,
            DecisionAction::AskAgent,
        ),
        Some(ConfirmationAction::Deny) => (
            DecisionOutcome::Denied,
            DecidedBy::Human,
            DecisionAction::Deny,
        ),
        None => (
            DecisionOutcome::Denied,
            DecidedBy::Unanswered,
            DecisionAction::Deny,
        ),
    };
    SecurityDecision::new(outcome, DecisionPoint::Confirmation, by, tool, action)
}

/// Deliver one client's answer to a parked confirmation.
pub(super) async fn confirm(
    pending: &PendingConfirmations,
    params: ChatAgentConfirmParams,
) -> ChatAgentConfirmResult {
    let sender = pending
        .lock()
        .await
        .remove(&(params.session_id, params.confirmation_id));
    let delivered = match sender {
        // `send` fails when the turn stopped waiting, which is the same
        // observable outcome as never having been asked.
        Some(sender) => sender
            .send(confirmation_action_to_core(params.action))
            .is_ok(),
        None => false,
    };
    ChatAgentConfirmResult { delivered }
}

/// Resolve the effective agent configuration for one turn.
///
/// The system prompt follows the same precedence as a plain completion, so a
/// profile means the same thing whichever path serves it. The context warning
/// fires at the daemon's configured `auto_compact_threshold`, the same value
/// clients read from status to decide when to compact.
pub(super) fn turn_config(
    params: &ChatAgentStartParams,
    profile_prompt: Option<String>,
    context_window: Option<u64>,
    auto_compact_threshold: u8,
) -> ChatConfig {
    let default = ChatConfig::default();
    let system_prompt =
        super::effective_system_prompt(profile_prompt.as_deref(), params.system_prompt.as_deref())
            .map_or(default.system_prompt.clone(), str::to_owned);
    ChatConfig {
        allow_destructive: params.allow_destructive,
        context_window,
        auto_compact_threshold,
        system_prompt,
        reasoning_effort: params.reasoning_effort,
        ..default
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use koteli_core::chat::{ChatBackend, ChatFailure};
    use koteli_core::model::ChatResponse;
    use koteli_core::tool::{ChatMessage, ToolCall, ToolDef};
    use koteli_protocol::{ChatCompletionParams, ChatConfirmationAction, LlmRequestContext};
    use koteli_shared::task::ToolPermissions;

    use super::*;
    use crate::chat_tools::{ChatWorkspaceStore, per_agent_runtime_with_shell};

    mod steering;

    /// Asks for one `write_file`, then answers in text once it has a result.
    struct WritesThenAnswers {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ChatBackend for WritesThenAnswers {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
            Ok(ChatResponse {
                content: if first {
                    String::new()
                } else {
                    "wrote it".into()
                },
                tool_calls: if first {
                    vec![ToolCall {
                        id: "call-1".into(),
                        name: "write_file".into(),
                        args: serde_json::json!({
                            "path": "notes.txt",
                            "content": "from the daemon"
                        }),
                    }]
                } else {
                    Vec::new()
                },
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    /// Refuses every request, so the turn ends in a failure.
    struct AlwaysFails;

    #[async_trait]
    impl ChatBackend for AlwaysFails {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Err(ChatFailure::invalid("provider refused"))
        }
    }

    fn turn(root: &tempfile::TempDir, allow_destructive: bool) -> PreparedAgentTurn {
        turn_with(
            root,
            Arc::new(WritesThenAnswers {
                calls: AtomicUsize::new(0),
            }),
            allow_destructive,
        )
    }

    fn turn_with(
        root: &tempfile::TempDir,
        backend: Arc<dyn ChatBackend>,
        allow_destructive: bool,
    ) -> PreparedAgentTurn {
        turn_after(
            root,
            backend,
            allow_destructive,
            Vec::new(),
            AgentTurnInput::Fresh(vec![ChatMessage::user("write notes")]),
        )
    }

    /// A turn continuing `history`, built the way the daemon builds one.
    fn turn_after(
        root: &tempfile::TempDir,
        backend: Arc<dyn ChatBackend>,
        allow_destructive: bool,
        history: Vec<ChatMessage>,
        input: AgentTurnInput,
    ) -> PreparedAgentTurn {
        let tools = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions {
                read: true,
                write: true,
                bash: false,
                web: false,
            },
            koteli_infrastructure::process::AgentShellMode::Disabled,
            None,
            ChatWorkspaceStore::WorkingTreeOnly,
            None,
            None,
        )
        .unwrap();
        PreparedAgentTurn::with_chat_backend(
            backend,
            tools,
            ChatConfig {
                allow_destructive,
                ..ChatConfig::default()
            },
            TurnHistory {
                messages: history,
                conversation_id: "conversation-1".into(),
                previous_manifest: None,
            },
            input,
        )
    }

    fn session() -> Arc<ChatSession> {
        Arc::new(ChatSession::new(
            "session-1".into(),
            ChatCompletionParams {
                profile_name: None,
                messages: Vec::new(),
                system_prompt: None,
                tools: Vec::new(),
                request_context: LlmRequestContext::default(),
            },
        ))
    }

    /// Every agent event published to a finished session, in cursor order.
    async fn published(session: &Arc<ChatSession>) -> Vec<ChatAgentEvent> {
        let (tx, mut rx) = mpsc::channel(256);
        let attach = {
            let session = session.clone();
            tokio::spawn(async move { session.attach(0, tx).await })
        };
        let mut events = Vec::new();
        while let Some(delta) = rx.recv().await {
            if let Some(event) = delta.event {
                events.push(*event);
            }
        }
        let _ = attach.await;
        events
    }

    fn names(events: &[ChatAgentEvent]) -> Vec<String> {
        events
            .iter()
            .map(|event| {
                serde_json::to_value(event).unwrap()["event"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    /// Answers at once, reporting exact usage.
    struct AnswersWithUsage;

    #[async_trait]
    impl ChatBackend for AnswersWithUsage {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Ok(ChatResponse {
                content: "done".into(),
                tool_calls: Vec::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 0,
                telemetry: Some(koteli_shared::context::LlmCallTelemetry {
                    usage: koteli_shared::context::LlmUsage {
                        status: koteli_shared::context::LlmUsageStatus::Exact,
                        input_tokens: Some(40),
                        output_tokens: Some(4),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            })
        }
    }

    #[tokio::test]
    async fn a_turn_counts_its_provider_calls() {
        let root = tempfile::tempdir().unwrap();
        let usage = ChatUsageTotals::default();

        run_turn(
            turn_with(&root, Arc::new(AnswersWithUsage), true)
                .with_usage(usage.clone(), "stub-model".into()),
            session(),
            Arc::new(Mutex::new(HashMap::new())),
            CONFIRMATION_TIMEOUT,
        )
        .await;

        let counted = usage.snapshot()["stub-model"];
        assert_eq!(
            (
                counted.model_calls,
                counted.estimated_calls,
                counted.input_tokens,
                counted.output_tokens
            ),
            (1, 0, 40, 4)
        );
    }

    #[tokio::test]
    async fn a_finished_turn_releases_its_delegation_progress_channel() {
        use crate::daemon::chat::coding_task::ProgressSink;

        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let progress = ProgressSink::default();

        run_turn(
            turn(&root, true).with_progress_sink(progress.clone()),
            session.clone(),
            pending.clone(),
            CONFIRMATION_TIMEOUT,
        )
        .await;

        assert!(
            !progress.is_set(),
            "the sink's retained sender would keep the event channel open \
             and wedge the turn's join with its forwarder"
        );
        assert!(pending.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_daemon_turn_executes_a_tool_against_the_workspace() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));

        run_turn(
            turn(&root, true),
            session.clone(),
            pending.clone(),
            CONFIRMATION_TIMEOUT,
        )
        .await;

        assert_eq!(
            std::fs::read_to_string(root.path().join("notes.txt")).unwrap(),
            "from the daemon\n",
            "the daemon, not the client, must have written the file"
        );
        let events = published(&session).await;
        let steps = names(&events);
        assert!(steps.contains(&"tool_call_made".to_string()), "{steps:?}");
        assert!(steps.contains(&"tool_success".to_string()), "{steps:?}");
        assert!(pending.lock().await.is_empty());

        // The turn hands back the whole history, tool traffic included, so
        // the client's next turn does not forget what the tool returned — and
        // does so before `Done`, so a client that stops at the end has it.
        let [
            ..,
            ChatAgentEvent::Transcript {
                messages,
                failed_turn: None,
            },
            ChatAgentEvent::Done,
        ] = events.as_slice()
        else {
            panic!("a successful turn must end with its transcript, then done: {steps:?}");
        };
        let wire = serde_json::to_value(messages).unwrap();
        let roles: Vec<_> = messages.iter().map(|message| message.role).collect();
        assert_eq!(
            roles,
            [
                koteli_protocol::ChatRole::User,
                koteli_protocol::ChatRole::Assistant,
                koteli_protocol::ChatRole::Tool,
                koteli_protocol::ChatRole::Assistant,
            ]
        );
        assert_eq!(wire[1]["tool_calls"][0]["id"], "call-1");
        assert_eq!(wire[2]["tool_call_id"], "call-1");
        assert_eq!(wire[3]["content"], "wrote it");
    }

    #[tokio::test]
    async fn a_failed_turn_rolls_back_only_itself_and_hands_back_its_retry() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let history = vec![
            ChatMessage::user("earlier"),
            ChatMessage::assistant("earlier answer"),
        ];

        run_turn(
            turn_after(
                &root,
                Arc::new(AlwaysFails),
                true,
                history.clone(),
                AgentTurnInput::Fresh(vec![ChatMessage::user("write notes")]),
            ),
            session.clone(),
            pending,
            CONFIRMATION_TIMEOUT,
        )
        .await;

        let events = published(&session).await;
        let steps = names(&events);
        let Some(ChatAgentEvent::Transcript {
            messages,
            failed_turn: Some(failed),
        }) = events.last()
        else {
            panic!("a failed turn must end with its rolled-back transcript: {steps:?}");
        };
        // The history survives; only the failed turn left it.
        let kept: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(kept, ["earlier", "earlier answer"]);
        assert_eq!((failed.turn_start, failed.checkpoint_len), (2, 2));
        assert_eq!(failed.prepared[0].content, "write notes");
        assert!(failed.retry_allowed);
        assert!(!steps.contains(&"done".to_string()), "{steps:?}");
    }

    /// A model that records every request's messages and answers "done".
    struct RecordingModel(std::sync::Mutex<Vec<Vec<String>>>);

    #[async_trait]
    impl koteli_core::model::SamplingBackend for RecordingModel {
        async fn think(
            &self,
            conversation: koteli_core::model::Conversation,
        ) -> Result<koteli_core::model::Response, koteli_shared::error::LLMError> {
            self.0.lock().unwrap().push(
                conversation
                    .messages
                    .iter()
                    .map(|message| message.content.clone())
                    .collect(),
            );
            Ok(koteli_core::model::Response {
                content: "done".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 0,
                usage: Default::default(),
                tool_calls: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn project_guidance_reaches_the_model_but_not_the_transcript() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let model = Arc::new(RecordingModel(std::sync::Mutex::new(Vec::new())));
        let tools = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions::default(),
            koteli_infrastructure::process::AgentShellMode::Disabled,
            None,
            ChatWorkspaceStore::WorkingTreeOnly,
            None,
            None,
        )
        .unwrap();
        let prepared = PreparedAgentTurn::new(
            model.clone(),
            tools,
            ChatConfig::default(),
            TurnHistory {
                messages: vec![ChatMessage::user("earlier"), ChatMessage::assistant("ok")],
                conversation_id: "conversation-1".into(),
                previous_manifest: None,
            },
            AgentTurnInput::Fresh(vec![ChatMessage::user("hello")]),
            Some(ChatMessage::untrusted_user(
                "Run make check.",
                crate::project_instructions::INSTRUCTIONS_SOURCE,
            )),
        );

        run_turn(prepared, session.clone(), pending, CONFIRMATION_TIMEOUT).await;

        let requests = model.0.lock().unwrap().clone();
        assert!(!requests.is_empty());
        for request in &requests {
            assert!(
                request[0].contains("Run make check.")
                    && request[0].contains("koteli_untrusted_data")
                    && request[0].contains("project_instructions"),
                "the guidance goes first, labelled untrusted: {request:?}"
            );
            assert_eq!(request[1], "earlier");
        }
        let events = published(&session).await;
        let Some(messages) = events.iter().find_map(|event| match event {
            ChatAgentEvent::Transcript { messages, .. } => Some(messages),
            _ => None,
        }) else {
            panic!("a turn publishes its transcript: {:?}", names(&events));
        };
        let kept: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(
            kept,
            ["earlier", "ok", "hello", "done"],
            "the guidance is never stored"
        );
    }

    #[tokio::test]
    async fn an_old_ephemeral_exchange_leaves_the_request_but_stays_stored_and_a_new_one_is_marked()
    {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let model = Arc::new(RecordingModel(std::sync::Mutex::new(Vec::new())));
        let tools = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions::default(),
            koteli_infrastructure::process::AgentShellMode::Disabled,
            None,
            ChatWorkspaceStore::WorkingTreeOnly,
            None,
            None,
        )
        .unwrap();
        let ephemeral = |mut message: ChatMessage| {
            message.scope = Some("ephemeral".into());
            message
        };
        let history = vec![
            ephemeral(ChatMessage::user("what is a trait?")),
            ephemeral(ChatMessage::assistant("a set of methods")),
            ChatMessage::user("fix src/a.rs"),
            ChatMessage::assistant("done"),
            ChatMessage::user("fix src/b.rs"),
            ChatMessage::assistant("done"),
        ];
        let prepared = PreparedAgentTurn::new_guided(
            model.clone(),
            tools,
            ChatConfig::default(),
            TurnHistory {
                messages: history,
                conversation_id: "conversation-1".into(),
                previous_manifest: None,
            },
            AgentTurnInput::Fresh(vec![ChatMessage::user("what is a lifetime?")]),
            Vec::new(),
        )
        .ephemeral(true);

        run_turn(prepared, session.clone(), pending, CONFIRMATION_TIMEOUT).await;

        let requests = model.0.lock().unwrap().clone();
        assert!(
            requests[0]
                .iter()
                .all(|text| !text.contains("what is a trait?")),
            "older than three user turns: {:?}",
            requests[0]
        );
        assert!(requests[0].iter().any(|text| text == "fix src/a.rs"));
        let stored = published(&session)
            .await
            .iter()
            .find_map(|event| match event {
                ChatAgentEvent::Transcript { messages, .. } => Some(messages.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            stored[0].content, "what is a trait?",
            "clients still see it"
        );
        let new: Vec<_> = stored[6..]
            .iter()
            .map(|message| message.scope.as_deref())
            .collect();
        assert!(
            !new.is_empty() && new.iter().all(|scope| *scope == Some("ephemeral")),
            "{new:?}"
        );
        assert!(stored[2].scope.is_none(), "a project turn stays unmarked");
    }

    #[tokio::test]
    async fn the_routing_note_follows_the_instructions_and_is_never_stored() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let model = Arc::new(RecordingModel(std::sync::Mutex::new(Vec::new())));
        let tools = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions::default(),
            koteli_infrastructure::process::AgentShellMode::Disabled,
            None,
            ChatWorkspaceStore::WorkingTreeOnly,
            None,
            None,
        )
        .unwrap();
        let prepared = PreparedAgentTurn::new_guided(
            model.clone(),
            tools,
            ChatConfig::default(),
            TurnHistory {
                messages: Vec::new(),
                conversation_id: "conversation-1".into(),
                previous_manifest: None,
            },
            AgentTurnInput::Fresh(vec![ChatMessage::user("fix add in src/math.rs")]),
            vec![
                ChatMessage::untrusted_user(
                    "Run make check.",
                    crate::project_instructions::INSTRUCTIONS_SOURCE,
                ),
                ChatMessage::untrusted_user(
                    "Routing: new_task with targets src/math.rs (names src/math.rs and asks to fix)",
                    "router",
                ),
            ],
        );

        run_turn(prepared, session.clone(), pending, CONFIRMATION_TIMEOUT).await;

        let requests = model.0.lock().unwrap().clone();
        assert!(
            requests[0][0].contains("Run make check."),
            "{:?}",
            requests[0]
        );
        assert!(requests[0][1].contains("Routing: new_task") && requests[0][1].contains("router"));
        assert_eq!(requests[0][2], "fix add in src/math.rs");
        let events = published(&session).await;
        let stored = events
            .iter()
            .find_map(|event| match event {
                ChatAgentEvent::Transcript { messages, .. } => Some(messages.clone()),
                _ => None,
            })
            .unwrap();
        assert!(
            stored
                .iter()
                .all(|message| !message.content.contains("Routing:"))
        );
    }

    /// Reads one file, then answers; records the thinking level of each call.
    struct ReadsThenAnswersRecordingEffort(
        std::sync::Mutex<Vec<Option<koteli_shared::reasoning::ReasoningEffort>>>,
    );

    #[async_trait]
    impl koteli_core::model::SamplingBackend for ReadsThenAnswersRecordingEffort {
        async fn think(
            &self,
            conversation: koteli_core::model::Conversation,
        ) -> Result<koteli_core::model::Response, koteli_shared::error::LLMError> {
            let mut calls = self.0.lock().unwrap();
            calls.push(conversation.reasoning_effort);
            let first = calls.len() == 1;
            Ok(koteli_core::model::Response {
                content: if first { String::new() } else { "done".into() },
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 0,
                usage: Default::default(),
                tool_calls: if first {
                    vec![ToolCall {
                        id: "call-1".into(),
                        name: "read_file".into(),
                        args: serde_json::json!({ "path": "notes.txt" }),
                    }]
                } else {
                    Vec::new()
                },
            })
        }
    }

    #[tokio::test]
    async fn every_model_call_of_a_turn_carries_its_reasoning_effort() {
        use koteli_shared::reasoning::ReasoningEffort;

        for (effort, label) in [(Some(ReasoningEffort::High), "high"), (None, "unset")] {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("notes.txt"), "hello").unwrap();
            let session = session();
            let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
            let model = Arc::new(ReadsThenAnswersRecordingEffort(std::sync::Mutex::new(
                Vec::new(),
            )));
            let tools = per_agent_runtime_with_shell(
                &root.path().to_string_lossy(),
                ToolPermissions {
                    read: true,
                    write: false,
                    bash: false,
                    web: false,
                },
                koteli_infrastructure::process::AgentShellMode::Disabled,
                None,
                ChatWorkspaceStore::WorkingTreeOnly,
                None,
                None,
            )
            .unwrap();
            let params = ChatAgentStartParams {
                skill: None,
                conversation_id: "conversation-1".into(),
                root: ".".into(),
                history: Vec::new(),
                messages: Vec::new(),
                retry: None,
                previous_manifest: None,
                profile: None,
                model_profile: None,
                model: None,
                reasoning_effort: effort,
                system_prompt: None,
                allow_destructive: false,
                interactive_input: false,
                unattended: None,
            };
            // WHY guidance: the guided backend wraps the model, and the level
            // must pass through it too.
            let prepared = PreparedAgentTurn::new(
                model.clone(),
                tools,
                turn_config(&params, None, None, 80),
                TurnHistory {
                    messages: Vec::new(),
                    conversation_id: "conversation-1".into(),
                    previous_manifest: None,
                },
                AgentTurnInput::Fresh(vec![ChatMessage::user("read notes")]),
                Some(ChatMessage::untrusted_user(
                    "Be brief.",
                    crate::project_instructions::INSTRUCTIONS_SOURCE,
                )),
            );

            run_turn(prepared, session, pending, CONFIRMATION_TIMEOUT).await;

            let calls = model.0.lock().unwrap().clone();
            assert_eq!(calls, vec![effort, effort], "{label}: one per call");
        }
    }

    #[tokio::test]
    async fn a_failed_turn_whose_delegated_work_landed_is_not_retryable() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let delegated = DelegatedWork::default();
        // What `run_coding_task` records once a delegated task merged.
        delegated.record();

        run_turn(
            turn_with(&root, Arc::new(AlwaysFails), true).with_delegated_work(delegated),
            session.clone(),
            pending,
            CONFIRMATION_TIMEOUT,
        )
        .await;

        let events = published(&session).await;
        let Some(ChatAgentEvent::Transcript {
            failed_turn: Some(failed),
            ..
        }) = events.last()
        else {
            panic!("a failed turn must end with its rolled-back transcript");
        };
        assert!(
            !failed.retry_allowed,
            "the delegated change survives the rollback, so a replay would repeat it"
        );
    }

    #[tokio::test]
    async fn a_retried_turn_replays_its_prepared_messages() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let history = vec![ChatMessage::user("earlier")];

        run_turn(
            turn_after(
                &root,
                Arc::new(WritesThenAnswers {
                    calls: AtomicUsize::new(0),
                }),
                true,
                history.clone(),
                AgentTurnInput::Retry(FailedTurn::prepared(
                    vec![ChatMessage::user("write notes")],
                    history.len(),
                )),
            ),
            session.clone(),
            pending,
            CONFIRMATION_TIMEOUT,
        )
        .await;

        assert_eq!(
            std::fs::read_to_string(root.path().join("notes.txt")).unwrap(),
            "from the daemon\n"
        );
        let events = published(&session).await;
        let Some(ChatAgentEvent::Transcript {
            messages,
            failed_turn: None,
        }) = events.iter().rev().nth(1)
        else {
            panic!("a successful retry must publish its transcript before done");
        };
        let contents: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(contents[..2], ["earlier", "write notes"]);
        assert_eq!(contents.last(), Some(&"wrote it"));
    }

    #[tokio::test]
    async fn forgetting_a_session_drops_only_its_own_confirmations() {
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let (mine, _mine_rx) = oneshot::channel();
        let (theirs, _theirs_rx) = oneshot::channel();
        pending
            .lock()
            .await
            .insert(("session-1".into(), "c1".into()), mine);
        pending
            .lock()
            .await
            .insert(("session-2".into(), "c1".into()), theirs);

        forget_session(&pending, "session-1").await;

        let remaining: Vec<_> = pending.lock().await.keys().cloned().collect();
        assert_eq!(remaining, [("session-2".to_string(), "c1".to_string())]);
    }

    #[tokio::test]
    async fn an_unanswered_confirmation_expires_and_denies_the_tool() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));

        // Nobody answers, so the parked sender expires and the call is denied.
        run_turn(
            turn(&root, false),
            session.clone(),
            pending.clone(),
            Duration::from_millis(50),
        )
        .await;

        // WHY not the request itself: a replay leaves out a settled prompt
        // (I-045 S6); its expiry is what a later client sees.
        let (output, mut deltas) = mpsc::channel(256);
        session
            .attach_accepting(0, output, &["prompt_resolved".into()])
            .await
            .unwrap();
        let expired = std::iter::from_fn(|| deltas.try_recv().ok()).any(|delta| {
            matches!(
                delta.event.as_deref(),
                Some(ChatAgentEvent::PromptResolved { answer: None, .. })
            )
        });
        assert!(expired, "the confirmation was asked and expired");
        assert!(
            !root.path().join("notes.txt").exists(),
            "an unanswered confirmation must not write"
        );
        assert!(pending.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_parked_confirmation_is_announced_on_the_bus_until_its_call_settles() {
        use koteli_shared::event::Event;

        let root = tempfile::tempdir().unwrap();
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = Arc::new(
            ChatSession::new(
                "session-1".into(),
                ChatCompletionParams {
                    profile_name: None,
                    messages: Vec::new(),
                    system_prompt: None,
                    tools: Vec::new(),
                    request_context: LlmRequestContext::default(),
                },
            )
            .announcing(super::super::session::TurnAnnouncer {
                events: crate::daemon::EventService::new(bus.clone()),
                session: "conversation".into(),
                turn_times: super::super::usage::ChatTurnTimes::default(),
            }),
        );

        // Nobody answers: the wait is announced, then cleared by the denial.
        run_turn(
            turn(&root, false),
            session.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            Duration::from_millis(50),
        )
        .await;

        let waits: Vec<_> = bus
            .replay(koteli_core::event::EventCursor::START)
            .await
            .unwrap()
            .records
            .into_iter()
            .filter_map(|record| match record.event {
                Event::ChatTurnAwaiting {
                    session,
                    turn_id,
                    tool,
                } => {
                    assert_eq!(
                        (session.as_str(), turn_id.as_str()),
                        ("conversation", "session-1")
                    );
                    Some(tool)
                }
                _ => None,
            })
            .collect();
        assert_eq!(waits, [Some("write_file".to_string()), None]);
        let decisions = decisions(&bus).await;
        assert_eq!(decisions.len(), 1, "{decisions:?}");
        assert_eq!(
            (decisions[0].outcome, decisions[0].by, decisions[0].action),
            (
                DecisionOutcome::Denied,
                DecidedBy::Unanswered,
                DecisionAction::Deny
            )
        );
        assert_eq!(decisions[0].subject, "write_file");
        assert_eq!(decisions[0].session.as_deref(), Some("conversation"));
    }

    async fn decisions(bus: &koteli_core::event::EventBus) -> Vec<SecurityDecision> {
        bus.replay(koteli_core::event::EventCursor::START)
            .await
            .unwrap()
            .records
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn an_answered_confirmation_is_recorded_before_the_tool_runs() {
        let root = tempfile::tempdir().unwrap();
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = Arc::new(
            ChatSession::new(
                "session-1".into(),
                ChatCompletionParams {
                    profile_name: None,
                    messages: Vec::new(),
                    system_prompt: None,
                    tools: Vec::new(),
                    request_context: LlmRequestContext::default(),
                },
            )
            .announcing(super::super::session::TurnAnnouncer {
                events: crate::daemon::EventService::new(bus.clone()),
                session: "conversation".into(),
                turn_times: super::super::usage::ChatTurnTimes::default(),
            }),
        );
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let prepared = turn(&root, false);
        let running = tokio::spawn({
            let session = session.clone();
            let pending = pending.clone();
            async move { run_turn(prepared, session, pending, CONFIRMATION_TIMEOUT).await }
        });
        let confirmation_id = loop {
            tokio::task::yield_now().await;
            let parked = pending.lock().await.keys().next().cloned();
            if let Some((_, id)) = parked {
                break id;
            }
        };

        let answer = confirm(
            &pending,
            ChatAgentConfirmParams {
                session_id: session.id.clone(),
                confirmation_id,
                action: ChatConfirmationAction::AllowOnce,
            },
        )
        .await;
        running.await.unwrap();

        assert!(answer.delivered);
        assert!(
            root.path().join("notes.txt").exists(),
            "the allowed call ran"
        );
        let decisions = decisions(&bus).await;
        assert_eq!(decisions.len(), 1, "{decisions:?}");
        assert_eq!(
            (decisions[0].outcome, decisions[0].by, decisions[0].action),
            (
                DecisionOutcome::Allowed,
                DecidedBy::Human,
                DecisionAction::AllowOnce
            )
        );
    }

    /// Run a writing turn recorded in `store` and answer its confirmation
    /// with `action`; the record the session keeps afterwards.
    async fn answered_with(
        action: ChatConfirmationAction,
    ) -> super::super::session_store::SessionRecord {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let store =
            super::super::session_store::SessionStore::new(state.path().join("conversations"));
        let id = store.create(None, None).unwrap().session_id;
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = announced_session(&bus);
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let prepared = turn(&root, false).with_recorder(Some(TurnRecorder {
            store: store.clone(),
            session_id: id.clone(),
        }));
        let running = tokio::spawn({
            let session = session.clone();
            let pending = pending.clone();
            async move { run_turn(prepared, session, pending, CONFIRMATION_TIMEOUT).await }
        });
        let confirmation_id = parked_id(&pending).await;
        let answer = confirm(
            &pending,
            ChatAgentConfirmParams {
                session_id: session.id.clone(),
                confirmation_id,
                action,
            },
        )
        .await;
        running.await.unwrap();
        assert!(answer.delivered);
        assert!(
            root.path().join("notes.txt").exists(),
            "the allowed call ran"
        );
        store.load(&id).unwrap().0
    }

    /// Reads `notes.txt`, then answers or, with `fails`, is refused.
    struct ReadsThen {
        fails: bool,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ChatBackend for ReadsThen {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
            if !first && self.fails {
                return Err(ChatFailure::invalid("provider refused"));
            }
            let read = ToolCall {
                id: "call-1".into(),
                name: "read_file".into(),
                args: serde_json::json!({"path": "notes.txt"}),
            };
            Ok(ChatResponse {
                content: if first { "" } else { "read it" }.into(),
                tool_calls: first.then_some(read).into_iter().collect(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    /// I-103 S12c: a turn's end stores the file versions it saw; of a file it
    /// read again, a turn that failed keeps the version known before, since
    /// what it read last may have left the conversation with it.
    #[tokio::test]
    async fn a_turns_end_stores_the_file_versions_it_saw() {
        use koteli_core::repository::content_hash;
        for (fails, kept) in [(false, b"two"), (true, b"one")] {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("notes.txt"), b"two").unwrap();
            let state = tempfile::tempdir().unwrap();
            let store = super::super::session_store::SessionStore::new(state.path().join("s"));
            let id = store.create(None, None).unwrap().session_id;
            let seen = SeenFiles::under("sub");
            seen.restore([("sub/notes.txt".to_owned(), content_hash(b"one"))].into());
            let tools = crate::chat_tools::turn_workspace(
                &root.path().to_string_lossy(),
                ToolPermissions::default(),
                koteli_infrastructure::process::AgentShellMode::Disabled,
                None,
                crate::chat_tools::TurnBase {
                    seen: seen.clone(),
                    ..ChatWorkspaceStore::WorkingTreeOnly.into()
                },
                None,
                None,
            )
            .unwrap()
            .into_runtime();
            let prepared = PreparedAgentTurn::with_chat_backend(
                Arc::new(ReadsThen {
                    fails,
                    calls: AtomicUsize::new(0),
                }),
                tools,
                ChatConfig::default(),
                TurnHistory {
                    messages: Vec::new(),
                    conversation_id: id.clone(),
                    previous_manifest: None,
                },
                AgentTurnInput::Fresh(vec![ChatMessage::user("read the notes")]),
            )
            .with_recorder(Some(TurnRecorder {
                store: store.clone(),
                session_id: id.clone(),
            }))
            .with_seen_files(seen);
            let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));

            run_turn(prepared, session(), pending, CONFIRMATION_TIMEOUT).await;

            assert_eq!(
                store.load(&id).unwrap().0.seen_files,
                [("sub/notes.txt".to_owned(), content_hash(kept))].into(),
                "fails: {fails}"
            );
        }
    }

    /// "Allow for this session" is kept with the session, so its next turn
    /// finds it; "allow once" is not.
    #[tokio::test]
    async fn allow_for_this_session_is_kept_with_the_session() {
        let allowed = answered_with(ChatConfirmationAction::AllowSession).await;
        let once = answered_with(ChatConfirmationAction::AllowOnce).await;

        assert!(allowed.destructive_allowed, "kept for the session");
        assert!(!once.destructive_allowed, "allow once grants nothing later");
    }

    /// A turn of a session that keeps its allow runs a destructive tool
    /// without asking anyone.
    #[tokio::test]
    async fn a_session_that_keeps_its_allow_runs_destructive_tools_unasked() {
        let root = tempfile::tempdir().unwrap();
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = announced_session(&bus);
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));

        let prepared = turn(&root, false).allowing_destructive();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            run_turn(prepared, session, pending.clone(), CONFIRMATION_TIMEOUT),
        )
        .await
        .expect("the turn ends without waiting for an answer");

        assert!(root.path().join("notes.txt").exists(), "the call ran");
        assert!(pending.lock().await.is_empty(), "nobody was asked");
    }

    /// A session for an agent turn of "conversation", announcing on `bus`.
    fn announced_session(bus: &Arc<koteli_core::event::EventBus>) -> Arc<ChatSession> {
        Arc::new(
            ChatSession::new(
                "session-1".into(),
                ChatCompletionParams {
                    profile_name: None,
                    messages: Vec::new(),
                    system_prompt: None,
                    tools: Vec::new(),
                    request_context: LlmRequestContext::default(),
                },
            )
            .announcing(super::super::session::TurnAnnouncer {
                events: crate::daemon::EventService::new(bus.clone()),
                session: "conversation".into(),
                turn_times: super::super::usage::ChatTurnTimes::default(),
            }),
        )
    }

    async fn parked_id(pending: &PendingConfirmations) -> String {
        loop {
            tokio::task::yield_now().await;
            if let Some((_, id)) = pending.lock().await.keys().next().cloned() {
                return id;
            }
        }
    }

    #[tokio::test]
    async fn in_automate_mode_a_confirmation_is_allowed_by_policy_unasked() {
        let root = tempfile::tempdir().unwrap();
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = announced_session(&bus);
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let prepared =
            turn(&root, false).with_unattended(UnattendedMode::Automate, Unattended::default());

        // Nobody attached, nobody answers: the turn still finishes.
        tokio::time::timeout(
            Duration::from_secs(10),
            run_turn(
                prepared,
                session.clone(),
                pending.clone(),
                CONFIRMATION_TIMEOUT,
            ),
        )
        .await
        .expect("automation never waits for a human");

        assert!(root.path().join("notes.txt").exists(), "the call ran");
        assert!(pending.lock().await.is_empty(), "nothing was parked");
        let decisions = decisions(&bus).await;
        assert_eq!(decisions.len(), 1, "{decisions:?}");
        assert_eq!(
            (decisions[0].outcome, decisions[0].by, decisions[0].action),
            (
                DecisionOutcome::Allowed,
                DecidedBy::Policy,
                DecisionAction::AllowOnce
            )
        );
        assert_eq!(decisions[0].subject, "write_file");
        // A client attaching now replays the whole turn.
        let (output, mut deltas) = mpsc::channel(256);
        session
            .attach_accepting(0, output, &["prompt_resolved".into()])
            .await
            .unwrap();
        let mut replay = Vec::new();
        while let Ok(delta) = deltas.try_recv() {
            replay.push(delta);
        }
        assert!(!replay.is_empty());
        assert!(
            !replay.iter().any(|delta| matches!(
                delta.event.as_deref(),
                Some(ChatAgentEvent::ConfirmRequest { .. })
            )),
            "no client is shown a prompt nobody will answer"
        );
        // What automation decided is kept for a client that attaches later.
        assert!(replay.iter().any(|delta| matches!(
            delta.event.as_deref(),
            Some(ChatAgentEvent::PromptResolved {
                name,
                answer: Some(koteli_protocol::ChatConfirmationAction::AllowOnce),
                by_client: Some(by),
                ..
            }) if name == "write_file" && by == koteli_protocol::BY_AUTOMATION
        )));
    }

    #[tokio::test]
    async fn in_wait_mode_a_prompt_with_no_client_outlasts_the_attached_timeout() {
        let root = tempfile::tempdir().unwrap();
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = announced_session(&bus);
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let prepared =
            turn(&root, false).with_unattended(UnattendedMode::Wait, Unattended::default());
        let timings = PromptTimings {
            attached: Duration::from_millis(20),
            unattended: Duration::from_secs(60),
        };
        let running = tokio::spawn({
            let (session, pending) = (session.clone(), pending.clone());
            async move { run_turn(prepared, session, pending, timings).await }
        });
        let id = parked_id(&pending).await;
        assert_eq!(session.awaiting().as_deref(), Some("write_file"));

        // Ten times the attached timeout later, the prompt still waits.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let answer = confirm(
            &pending,
            ChatAgentConfirmParams {
                session_id: session.id.clone(),
                confirmation_id: id,
                action: ChatConfirmationAction::AllowOnce,
            },
        )
        .await;
        running.await.unwrap();

        assert!(answer.delivered, "a late human still answers");
        assert!(root.path().join("notes.txt").exists());
        assert_eq!(session.awaiting(), None);
    }

    #[tokio::test]
    async fn in_wait_mode_an_attached_client_has_the_attached_timeout() {
        let root = tempfile::tempdir().unwrap();
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = announced_session(&bus);
        let (output, mut deltas) = mpsc::channel(64);
        let client = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        let drain = tokio::spawn(async move { while deltas.recv().await.is_some() {} });
        let prepared =
            turn(&root, false).with_unattended(UnattendedMode::Wait, Unattended::default());
        let timings = PromptTimings {
            attached: Duration::from_millis(50),
            unattended: Duration::from_secs(60),
        };

        tokio::time::timeout(
            Duration::from_secs(10),
            run_turn(prepared, session.clone(), Arc::default(), timings),
        )
        .await
        .expect("denied 50 ms after the prompt, with a client attached");

        assert!(
            !root.path().join("notes.txt").exists(),
            "the call was denied"
        );
        let decisions = decisions(&bus).await;
        assert_eq!(decisions[0].by, DecidedBy::Unanswered);
        client.await.unwrap().unwrap();
        drain.await.unwrap();
        // Every client closes the expired prompt: answered by nobody.
        let (output, mut deltas) = mpsc::channel(256);
        session
            .attach_accepting(0, output, &["prompt_resolved".into()])
            .await
            .unwrap();
        let expired = std::iter::from_fn(|| deltas.try_recv().ok()).any(|delta| {
            matches!(
                delta.event.as_deref(),
                Some(ChatAgentEvent::PromptResolved {
                    answer: None,
                    by_client: None,
                    ..
                })
            )
        });
        assert!(expired, "the expiry is published");
    }

    #[test]
    fn asking_the_agent_instead_is_a_denial_without_the_message() {
        let decision = confirmation_decision(
            "write_file",
            Some(&ConfirmationAction::AskAgent("my secret plan".into())),
        );
        assert_eq!(decision.outcome, DecisionOutcome::Denied);
        assert_eq!(decision.action, DecisionAction::AskAgent);
        assert!(decision.reason.is_empty());
        assert!(!format!("{decision:?}").contains("secret"));
    }

    #[tokio::test]
    async fn a_confirmation_answered_by_id_reaches_the_parked_sender() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let prepared = turn(&root, false);
        let running = tokio::spawn({
            let session = session.clone();
            let pending = pending.clone();
            async move { run_turn(prepared, session, pending, CONFIRMATION_TIMEOUT).await }
        });

        let confirmation_id = loop {
            tokio::task::yield_now().await;
            let parked = pending.lock().await.keys().next().cloned();
            if let Some((_, id)) = parked {
                break id;
            }
        };
        let answer = confirm(
            &pending,
            ChatAgentConfirmParams {
                session_id: session.id.clone(),
                confirmation_id,
                action: ChatConfirmationAction::AllowOnce,
            },
        )
        .await;
        running.await.unwrap();

        assert!(answer.delivered);
        let steps = names(&published(&session).await);
        assert!(steps.contains(&"tool_success".to_string()), "{steps:?}");
    }
}
