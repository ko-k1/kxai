//! One daemon-owned provider stream with bounded replay for many attachments.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use koteli_protocol::{
    ChatAgentEvent, ChatCompletionParams, ChatCompletionResult, ChatFailure, ChatSessionDelta,
    ChatSessionStatus, ChatStreamDelta,
};
use koteli_shared::event::{ChatTurnOutcome, Event, SecurityDecision};
use tokio::sync::{Mutex, broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use tracing::warn;

use super::usage::ChatTurnTimes;
use crate::daemon::EventService;

const CHAT_SESSION_REPLAY_CAPACITY: usize = 4_096;
const CHAT_SESSION_BROADCAST_CAPACITY: usize = 256;

/// How long an interrupt waits for a stopped turn to keep its work before
/// it aborts the turn's task, losing it (I-092, D33).
pub(super) const TURN_STOP_GRACE: Duration = Duration::from_secs(10);

const STATUS_RUNNING: u8 = 0;
const STATUS_COMPLETED: u8 = 1;
const STATUS_FAILED: u8 = 2;

pub(super) type SessionTerminal = Result<ChatCompletionResult, ChatFailure>;

#[derive(Debug, thiserror::Error)]
pub enum ChatSessionError {
    #[error("chat session is unavailable")]
    NotFound,
    #[error(
        "chat session replay is no longer available at cursor {requested}; oldest retained cursor is {oldest}"
    )]
    ReplayGap { requested: u64, oldest: u64 },
    #[error("chat session cursor {requested} is ahead of next cursor {next}")]
    CursorAhead { requested: u64, next: u64 },
    #[error("chat session attachment disconnected")]
    Detached,
    #[error("a turn is already running for this conversation; wait for it or interrupt it")]
    TurnInProgress,
    /// A message sent into a running turn found none, or one ending: its
    /// sender sends it as the next turn instead.
    #[error("no turn is running for this session to take the message; send it as a turn")]
    NoRunningTurn,
    /// The request itself is malformed: the caller's mistake, which sending
    /// it again cannot mend.
    #[error("{0}")]
    InvalidRequest(String),
    /// A message that would join a running task found it with no worker
    /// running (I-063 S2): validating, reviewed, or between attempts.
    #[error("{0}")]
    TaskNotWorking(String),
    #[error("{0}")]
    Provider(ChatFailure),
    /// The turn named a skill the daemon found none of (ADR-0020): the
    /// user's typo, refused before any model call.
    #[error("{0}")]
    NoSuchSkill(String),
    /// The stored conversation refused the turn (ADR-0015).
    #[error(transparent)]
    Conversation(#[from] super::session_store::SessionError),
}

/// Consistent point-in-time view of a session, read under one lock.
pub(super) struct SessionSnapshot {
    pub status: ChatSessionStatus,
    pub next_cursor: u64,
    /// Oldest cursor still in the replay buffer; `next_cursor` when empty.
    pub oldest_cursor: u64,
    pub terminal: Option<SessionTerminal>,
    /// Time from its start to now, or to its end.
    pub elapsed: Duration,
}

pub(super) struct ChatSession {
    pub id: String,
    pub request: ChatCompletionParams,
    state: Mutex<ChatSessionState>,
    updates: broadcast::Sender<SessionUpdate>,
    status: AtomicU8,
    task: Mutex<Option<JoinHandle<()>>>,
    /// Asks an agent turn to stop and keep its work; `None` for other turns,
    /// which an interrupt aborts.
    stop: std::sync::Mutex<Option<koteli_core::chat::TurnStop>>,
    /// What an agent turn did so far, for a side question asked while it
    /// runs (I-094); `None` for other turns.
    progress: std::sync::Mutex<Option<koteli_core::chat::TurnProgress>>,
    /// Where a message sent into an agent turn waits for its next model
    /// call; `None` for other turns.
    inbox: std::sync::Mutex<Option<koteli_core::chat::TurnInbox>>,
    /// Set when the daemon's stop, not a client, stops the turn, which then
    /// stores itself `interrupted` (I-092, D34).
    stopping_for_shutdown: std::sync::atomic::AtomicBool,
    /// Set for agent turns, which announce their end on the event bus.
    announcer: Option<TurnAnnouncer>,
    started: Instant,
    /// How many clients are attached now: a parked prompt waits longer
    /// while there are none (ADR-0015 Decision 4).
    attached: watch::Sender<usize>,
    /// The prompt the turn waits on a human for, if any: what
    /// `conversation.list` reports as awaiting.
    awaiting: std::sync::Mutex<Option<String>>,
}

/// The prompts a run of deltas settles: answered, expired, or automated.
fn settled_prompts(deltas: &[ChatSessionDelta]) -> std::collections::HashSet<String> {
    deltas
        .iter()
        .filter_map(|delta| match delta.event.as_deref() {
            Some(ChatAgentEvent::PromptResolved { id, .. }) => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// Whether `delta` asks a prompt already in `settled`.
fn is_settled_prompt(
    delta: &ChatSessionDelta,
    settled: &std::collections::HashSet<String>,
) -> bool {
    matches!(
        delta.event.as_deref(),
        Some(ChatAgentEvent::ConfirmRequest { id, .. }) if settled.contains(id)
    )
}

/// Counts one attachment for as long as it lives.
struct Attachment<'a>(&'a watch::Sender<usize>);

impl<'a> Attachment<'a> {
    fn new(attached: &'a watch::Sender<usize>) -> Self {
        attached.send_modify(|count| *count = count.saturating_add(1));
        Self(attached)
    }
}

impl Drop for Attachment<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count = count.saturating_sub(1));
    }
}

/// Where an agent turn announces its end (ADR-0012: the session root card).
pub(super) struct TurnAnnouncer {
    pub(super) events: EventService,
    /// The conversation id the turn belongs to.
    pub(super) session: String,
    /// Where the turn's duration is counted when it ends.
    pub(super) turn_times: ChatTurnTimes,
}

struct ChatSessionState {
    replay: VecDeque<ChatSessionDelta>,
    next_cursor: u64,
    terminal: Option<SessionTerminal>,
    /// How long the run took, once it has ended.
    ran_for: Option<Duration>,
}

/// Keep one full live tail per call in the replay.
///
/// WHY: a `ToolOutput` snapshot carries up to 64 KiB, and a running command
/// sends one every 200 ms. Retaining each one would pin hundreds of MiB of
/// superseded tails for a late attachment that only needs the newest. The
/// older snapshots keep their cursor and event shape but lose the text, so
/// the cursor sequence stays contiguous and replay stays gap-free.
fn supersede_live_output(replay: &mut VecDeque<ChatSessionDelta>, event: &ChatAgentEvent) {
    let id = match event {
        ChatAgentEvent::ToolOutput { id, .. }
        | ChatAgentEvent::ToolSuccess { id, .. }
        | ChatAgentEvent::ToolError { id, .. } => id,
        _ => return,
    };
    for delta in replay.iter_mut() {
        if let Some(ChatAgentEvent::ToolOutput {
            id: retained_id,
            text,
            ..
        }) = delta.event.as_deref_mut()
            && retained_id == id
        {
            text.clear();
        }
    }
}

#[derive(Clone)]
enum SessionUpdate {
    Delta(ChatSessionDelta),
    Terminal,
}

impl ChatSession {
    pub(super) fn new(id: String, request: ChatCompletionParams) -> Self {
        let (updates, _) = broadcast::channel(CHAT_SESSION_BROADCAST_CAPACITY);
        Self {
            id,
            request,
            state: Mutex::new(ChatSessionState {
                replay: VecDeque::new(),
                next_cursor: 0,
                terminal: None,
                ran_for: None,
            }),
            updates,
            status: AtomicU8::new(STATUS_RUNNING),
            task: Mutex::new(None),
            stop: std::sync::Mutex::new(None),
            progress: std::sync::Mutex::new(None),
            inbox: std::sync::Mutex::new(None),
            stopping_for_shutdown: std::sync::atomic::AtomicBool::new(false),
            announcer: None,
            started: Instant::now(),
            attached: watch::channel(0).0,
            awaiting: std::sync::Mutex::new(None),
        }
    }

    /// Announce this turn's end through `announcer` once it finishes.
    pub(super) fn announcing(mut self, announcer: TurnAnnouncer) -> Self {
        self.announcer = Some(announcer);
        self
    }

    pub(super) async fn store_task(&self, handle: JoinHandle<()>) {
        *self.task.lock().await = Some(handle);
    }

    /// Let an interrupt stop this turn through `stop`, so it keeps its
    /// work, before it aborts it (I-092, D33).
    pub(super) fn store_stop(&self, stop: koteli_core::chat::TurnStop) {
        *self
            .stop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stop);
    }

    /// Let a side question read what this agent turn did so far (I-094).
    pub(super) fn store_progress(&self, progress: koteli_core::chat::TurnProgress) {
        *self
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(progress);
    }

    /// Let a message sent into this agent turn join it.
    pub(super) fn store_inbox(&self, inbox: koteli_core::chat::TurnInbox) {
        *self
            .inbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(inbox);
    }

    /// Hand `message` to this turn, which reads it at its next model call;
    /// given back when the turn takes none (not an agent turn, not started,
    /// or ending).
    pub(super) fn steer(
        &self,
        message: koteli_core::chat::SteeredMessage,
    ) -> Result<(), koteli_core::chat::SteeredMessage> {
        match self
            .inbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            Some(inbox) => inbox.push(message),
            None => Err(message),
        }
    }

    /// This agent turn's request and completed tool batches so far; empty
    /// for a turn that shares none or has ended.
    pub(super) fn progress_snapshot(&self) -> Vec<koteli_core::tool::ChatMessage> {
        self.progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(koteli_core::chat::TurnProgress::snapshot)
            .unwrap_or_default()
    }

    /// Stop the turn because the daemon stops (I-092, D34): as
    /// [`Self::interrupt`], the turn storing itself `interrupted`.
    pub(super) async fn stop_for_shutdown(&self) -> bool {
        self.stopping_for_shutdown
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.interrupt().await
    }

    /// Whether the daemon's stop, not a client, stopped the turn.
    pub(super) fn stopping_for_shutdown(&self) -> bool {
        self.stopping_for_shutdown
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// End a turn that a stop ended, as an interrupt ends one.
    pub(super) async fn finish_interrupted(&self, terminal: SessionTerminal) -> bool {
        self.finish_as(terminal, ChatTurnOutcome::Interrupted).await
    }

    pub(super) fn status(&self) -> ChatSessionStatus {
        match self.status.load(Ordering::Acquire) {
            STATUS_COMPLETED => ChatSessionStatus::Completed,
            STATUS_FAILED => ChatSessionStatus::Failed,
            _ => ChatSessionStatus::Running,
        }
    }

    pub(super) async fn snapshot(&self) -> SessionSnapshot {
        let state = self.state.lock().await;
        let status = match state.terminal.as_ref() {
            Some(Ok(_)) => ChatSessionStatus::Completed,
            Some(Err(_)) => ChatSessionStatus::Failed,
            None => ChatSessionStatus::Running,
        };
        SessionSnapshot {
            status,
            next_cursor: state.next_cursor,
            oldest_cursor: state
                .replay
                .front()
                .map_or(state.next_cursor, |delta| delta.cursor),
            terminal: state.terminal.clone(),
            elapsed: state.ran_for.unwrap_or_else(|| self.started.elapsed()),
        }
    }

    /// [`Self::attach_accepting`] with no newer events accepted.
    #[cfg(test)]
    pub(super) async fn attach(
        &self,
        cursor: u64,
        output: mpsc::Sender<ChatSessionDelta>,
    ) -> Result<ChatCompletionResult, ChatSessionError> {
        self.attach_accepting(cursor, output, &[]).await
    }

    /// Replay deltas from `cursor`, follow live updates, then return the
    /// terminal result shared by every attachment. Newer events are sent
    /// only when named in `accepted`; every other one becomes an empty delta
    /// at its cursor.
    ///
    /// WHY an empty delta, not nothing: clients require an unbroken cursor
    /// sequence, and an older client fails a whole frame on an event it
    /// cannot decode (ADR-0015 Decision 5).
    pub(super) async fn attach_accepting(
        &self,
        cursor: u64,
        output: mpsc::Sender<ChatSessionDelta>,
        accepted: &[String],
    ) -> Result<ChatCompletionResult, ChatSessionError> {
        let typed_prompts = accepted
            .iter()
            .any(|name| name == koteli_protocol::EVENT_PROMPT);
        let empty_delta = |delta: ChatSessionDelta| ChatSessionDelta {
            session_id: delta.session_id,
            cursor: delta.cursor,
            reasoning: String::new(),
            content: String::new(),
            retry: None,
            event: None,
        };
        let visible = |mut delta: ChatSessionDelta| {
            // WHY on the way out: the replay keeps the one `ConfirmRequest`,
            // and each attachment gets the shape it decodes.
            if typed_prompts
                && let Some(ChatAgentEvent::ConfirmRequest { id, name, details }) =
                    delta.event.as_deref()
            {
                delta.event = Some(Box::new(super::prompt::typed_prompt(id, name, details)));
                return delta;
            }
            let hidden = delta
                .event
                .as_deref()
                .and_then(ChatAgentEvent::opt_in_name)
                .is_some_and(|name| !accepted.iter().any(|wanted| wanted == name));
            if hidden {
                ChatSessionDelta {
                    session_id: delta.session_id,
                    cursor: delta.cursor,
                    reasoning: String::new(),
                    content: String::new(),
                    retry: None,
                    event: None,
                }
            } else {
                delta
            }
        };
        let _attachment = Attachment::new(&self.attached);
        let mut updates = self.updates.subscribe();
        let mut next_cursor = cursor;

        loop {
            let (replay, terminal) = self.replay_from(next_cursor).await?;
            // WHY: a client that attaches mid-turn replays it from the
            // start, and must not be asked again what was already settled
            // (seen live in I-045 S6: a resumed CLI re-asked an allowed
            // delegation and took the next answer meant for a question).
            let settled = settled_prompts(&replay);
            for delta in replay {
                next_cursor = delta.cursor.saturating_add(1);
                let delta = if is_settled_prompt(&delta, &settled) {
                    empty_delta(delta)
                } else {
                    visible(delta)
                };
                output
                    .send(delta)
                    .await
                    .map_err(|_| ChatSessionError::Detached)?;
            }
            if let Some(terminal) = terminal {
                return terminal.map_err(ChatSessionError::Provider);
            }

            match updates.recv().await {
                Ok(SessionUpdate::Delta(delta)) if delta.cursor < next_cursor => {}
                Ok(SessionUpdate::Delta(delta)) if delta.cursor == next_cursor => {
                    next_cursor = next_cursor.saturating_add(1);
                    output
                        .send(visible(delta))
                        .await
                        .map_err(|_| ChatSessionError::Detached)?;
                }
                Ok(SessionUpdate::Delta(_))
                | Ok(SessionUpdate::Terminal)
                | Err(broadcast::error::RecvError::Lagged(_)) => {
                    // The next loop iteration recovers missed updates from the
                    // replay buffer and observes terminal state atomically.
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(ChatSessionError::NotFound);
                }
            }
        }
    }

    /// The prompt the turn waits on a human for, if any.
    pub(super) fn awaiting(&self) -> Option<String> {
        self.awaiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Follow how many clients are attached.
    pub(super) fn attachments(&self) -> watch::Receiver<usize> {
        self.attached.subscribe()
    }

    pub(super) async fn publish(&self, delta: ChatStreamDelta) {
        self.push(|cursor| ChatSessionDelta {
            session_id: self.id.clone(),
            cursor,
            reasoning: delta.reasoning,
            content: delta.content,
            retry: delta.retry,
            event: None,
        })
        .await;
    }

    /// Publish one agent-loop step on the same cursor sequence as text.
    ///
    /// WHY: an agent turn interleaves tokens with tool calls and
    /// confirmations. Sharing one cursor keeps replay ordering exact for a
    /// client that reconnects mid-turn, instead of two streams to reconcile.
    pub(super) async fn publish_event(&self, event: ChatAgentEvent) {
        self.push(|cursor| ChatSessionDelta {
            session_id: self.id.clone(),
            cursor,
            reasoning: String::new(),
            content: String::new(),
            retry: None,
            event: Some(Box::new(event)),
        })
        .await;
    }

    /// Assign the next cursor, retain the delta for replay, and broadcast it.
    async fn push(&self, build: impl FnOnce(u64) -> ChatSessionDelta) {
        let sequenced = {
            let mut state = self.state.lock().await;
            let sequenced = build(state.next_cursor);
            state.next_cursor = state.next_cursor.saturating_add(1);
            if let Some(event) = sequenced.event.as_deref() {
                supersede_live_output(&mut state.replay, event);
            }
            state.replay.push_back(sequenced.clone());
            if state.replay.len() > CHAT_SESSION_REPLAY_CAPACITY {
                state.replay.pop_front();
            }
            sequenced
        };
        let _ = self.updates.send(SessionUpdate::Delta(sequenced));
    }

    /// Record the terminal result once. Returns `false` (and drops
    /// `terminal`) when another result was already recorded.
    pub(super) async fn finish(&self, terminal: SessionTerminal) -> bool {
        let outcome = if terminal.is_ok() {
            ChatTurnOutcome::Completed
        } else {
            ChatTurnOutcome::Failed
        };
        self.finish_as(terminal, outcome).await
    }

    /// Announce that the turn waits for a human to approve a call of
    /// `tool`, or no longer does (`None`). Only agent turns announce.
    pub(super) async fn announce_awaiting(&self, tool: Option<String>) {
        {
            let mut awaiting = self
                .awaiting
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // WHY: an answer, an expiry, and the call's own result each say
            // the wait is over; the bus hears it once.
            if tool.is_none() && awaiting.is_none() {
                return;
            }
            *awaiting = tool.clone();
        }
        let Some(announcer) = &self.announcer else {
            return;
        };
        let awaiting = Event::ChatTurnAwaiting {
            session: announcer.session.clone(),
            turn_id: self.id.clone(),
            tool,
        };
        if let Err(error) = announcer.events.publish(awaiting).await {
            warn!(turn = %self.id, %error, "could not announce the chat turn's approval wait");
        }
    }

    /// Record a security decision this turn made, naming its conversation.
    /// Only agent turns announce, so only they record.
    pub(super) async fn announce_decision(&self, decision: SecurityDecision) {
        let Some(announcer) = &self.announcer else {
            return;
        };
        let decision = decision.with_session(announcer.session.clone());
        if let Err(error) = announcer
            .events
            .publish(Event::SecurityDecision(decision))
            .await
        {
            warn!(turn = %self.id, %error, "could not record a security decision");
        }
    }

    async fn finish_as(&self, terminal: SessionTerminal, outcome: ChatTurnOutcome) -> bool {
        let status = if terminal.is_ok() {
            STATUS_COMPLETED
        } else {
            STATUS_FAILED
        };
        if self
            .status
            .compare_exchange(STATUS_RUNNING, status, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let ran_for = self.started.elapsed();
        {
            let mut state = self.state.lock().await;
            state.terminal = Some(terminal);
            state.ran_for = Some(ran_for);
        }
        let _ = self.updates.send(SessionUpdate::Terminal);
        // INVARIANT: only the call that won the status exchange gets here, so
        // a started turn announces exactly one end — an interrupt included,
        // which aborts the turn's own task before it could announce anything.
        if let Some(announcer) = &self.announcer {
            let ended = Event::ChatTurnEnded {
                session: announcer.session.clone(),
                turn_id: self.id.clone(),
                outcome,
            };
            if let Err(error) = announcer.events.publish(ended).await {
                warn!(turn = %self.id, %error, "could not announce the chat turn's end");
            }
            announcer.turn_times.record(outcome, ran_for);
        }
        true
    }

    /// Stop the turn and fail every attachment. Returns `false` when the
    /// session reached a terminal state first.
    ///
    /// An agent turn is asked to stop and given [`TURN_STOP_GRACE`] to keep
    /// its completed work and store its end itself (I-092, D33); a turn
    /// that has not ended by then, and any other turn, is aborted, losing
    /// what it staged. A second interrupt meanwhile waits for that end, and
    /// a task that ended without announcing one is ended here.
    pub(super) async fn interrupt(&self) -> bool {
        if self.status() != ChatSessionStatus::Running {
            return false;
        }
        let stop = self
            .stop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let handle = self.task.lock().await.take();
        match (stop, handle) {
            (Some(stop), Some(mut handle)) => {
                stop.request();
                match tokio::time::timeout(TURN_STOP_GRACE, &mut handle).await {
                    Ok(joined) => {
                        if let Err(error) = joined {
                            warn!(turn = %self.id, %error, "a stopped turn's task failed before it ended");
                        }
                        // WHY true: the turn ended on this request, keeping
                        // its work, and announced its end as interrupted.
                        if self.status() != ChatSessionStatus::Running {
                            return self.status() != ChatSessionStatus::Completed;
                        }
                        // A task that ended without announcing its end (it
                        // panicked) leaves the end to this call, below.
                    }
                    Err(_) => {
                        warn!(turn = %self.id, "a stopped turn did not end in time; aborting it");
                        handle.abort();
                    }
                }
            }
            (Some(stop), None) => {
                // WHY wait: another interrupt holds the task and waits for
                // the turn to keep its work and announce its own end, the one
                // naming what it kept; ending it here first would replace
                // that end with a plain one (I-092 review).
                stop.request();
                if self.settled_within(TURN_STOP_GRACE).await {
                    return self.status() != ChatSessionStatus::Completed;
                }
            }
            (None, Some(handle)) => handle.abort(),
            (None, None) => {}
        }
        self.finish_as(
            Err(ChatFailure::invalid("chat session interrupted")),
            ChatTurnOutcome::Interrupted,
        )
        .await
    }

    /// Whether the turn reached a terminal state within `limit`.
    ///
    /// WHY polled: an interrupt is rare and short, and a poll cannot miss a
    /// terminal state announced before it started watching.
    async fn settled_within(&self, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        while self.status() == ChatSessionStatus::Running {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        true
    }

    async fn replay_from(
        &self,
        cursor: u64,
    ) -> Result<(Vec<ChatSessionDelta>, Option<SessionTerminal>), ChatSessionError> {
        let state = self.state.lock().await;
        if cursor > state.next_cursor {
            return Err(ChatSessionError::CursorAhead {
                requested: cursor,
                next: state.next_cursor,
            });
        }
        if let Some(oldest) = state.replay.front().map(|delta| delta.cursor)
            && cursor < oldest
        {
            return Err(ChatSessionError::ReplayGap {
                requested: cursor,
                oldest,
            });
        }
        Ok((
            state
                .replay
                .iter()
                .filter(|delta| delta.cursor >= cursor)
                .cloned()
                .collect(),
            state.terminal.clone(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    fn request() -> ChatCompletionParams {
        ChatCompletionParams {
            profile_name: None,
            messages: Vec::new(),
            system_prompt: None,
            tools: Vec::new(),
            request_context: Default::default(),
        }
    }

    fn completion(content: &str) -> ChatCompletionResult {
        ChatCompletionResult {
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 1,
            telemetry: None,
        }
    }

    /// Newer events reach only attachments that asked for them; every other
    /// attachment gets an empty delta at the same cursor (ADR-0015).
    #[tokio::test]
    async fn newer_events_reach_only_attachments_that_name_them() {
        let session = Arc::new(ChatSession::new("s".into(), request()));
        session
            .publish_event(ChatAgentEvent::UserMessage {
                messages: Vec::new(),
                by_client: "client-1".into(),
            })
            .await;
        session.publish_event(ChatAgentEvent::Done).await;
        session.finish(Ok(completion("done"))).await;

        let read = |accepted: Vec<String>| {
            let session = session.clone();
            async move {
                let (output, mut deltas) = mpsc::channel(8);
                session
                    .attach_accepting(0, output, &accepted)
                    .await
                    .unwrap();
                let mut seen = Vec::new();
                while let Ok(delta) = deltas.try_recv() {
                    seen.push(delta);
                }
                seen
            }
        };
        let older = read(Vec::new()).await;
        let newer = read(vec!["user_message".into()]).await;

        // Both sequences are unbroken: 0, 1.
        for seen in [&older, &newer] {
            assert_eq!(seen.iter().map(|d| d.cursor).collect::<Vec<_>>(), [0, 1]);
            assert!(matches!(
                seen[1].event.as_deref(),
                Some(ChatAgentEvent::Done)
            ));
        }
        assert!(older[0].event.is_none(), "an empty delta in its place");
        assert!(older[0].content.is_empty());
        assert!(matches!(
            newer[0].event.as_deref(),
            Some(ChatAgentEvent::UserMessage { by_client, .. }) if by_client == "client-1"
        ));
    }

    /// One prompt, one cursor: typed for an attachment that asks for it,
    /// the `ConfirmRequest` it always was for every other (ADR-0015).
    #[tokio::test]
    async fn a_prompt_reaches_each_attachment_in_the_shape_it_decodes() {
        let session = Arc::new(ChatSession::new("s".into(), request()));
        session
            .publish_event(ChatAgentEvent::ConfirmRequest {
                id: "call-1".into(),
                name: "write_file".into(),
                details: "notes.txt".into(),
            })
            .await;
        session.finish(Ok(completion("done"))).await;

        let first = |accepted: Vec<String>| {
            let session = session.clone();
            async move {
                let (output, mut deltas) = mpsc::channel(4);
                session
                    .attach_accepting(0, output, &accepted)
                    .await
                    .unwrap();
                deltas.try_recv().unwrap()
            }
        };
        let older = first(Vec::new()).await;
        let newer = first(vec!["prompt".into()]).await;

        assert_eq!((older.cursor, newer.cursor), (0, 0));
        assert!(matches!(
            older.event.as_deref(),
            Some(ChatAgentEvent::ConfirmRequest { .. })
        ));
        assert!(matches!(
            newer.event.as_deref(),
            Some(ChatAgentEvent::Prompt {
                id,
                kind: koteli_protocol::PromptKind::ToolPermission { tool },
                ..
            }) if id == "call-1" && tool == "write_file"
        ));
    }

    /// A client attaching mid-turn is not asked again what was settled; a
    /// prompt still open reaches it (seen live in I-045 S6).
    #[tokio::test]
    async fn a_replay_does_not_ask_a_settled_prompt_again() {
        let session = Arc::new(ChatSession::new("s".into(), request()));
        let asked = |id: &str| ChatAgentEvent::ConfirmRequest {
            id: id.into(),
            name: "write_file".into(),
            details: String::new(),
        };
        session.publish_event(asked("settled")).await;
        session
            .publish_event(ChatAgentEvent::PromptResolved {
                id: "settled".into(),
                name: "write_file".into(),
                answer: Some(koteli_protocol::ChatConfirmationAction::AllowOnce),
                by_client: Some("client-1".into()),
            })
            .await;
        session.publish_event(asked("open")).await;
        session.finish(Ok(completion("done"))).await;

        for accepted in [Vec::new(), vec!["prompt".into(), "prompt_resolved".into()]] {
            let (output, mut deltas) = mpsc::channel(8);
            session
                .attach_accepting(0, output, &accepted)
                .await
                .unwrap();
            let seen: Vec<_> = std::iter::from_fn(|| deltas.try_recv().ok()).collect();

            assert_eq!(seen.iter().map(|d| d.cursor).collect::<Vec<_>>(), [0, 1, 2]);
            assert!(
                seen[0].event.is_none(),
                "{accepted:?}: the settled prompt is not asked"
            );
            assert!(
                matches!(
                    seen[2].event.as_deref(),
                    Some(ChatAgentEvent::ConfirmRequest { id, .. } | ChatAgentEvent::Prompt { id, .. })
                        if id == "open"
                ),
                "{accepted:?}: the open prompt still is"
            );
        }
    }

    #[tokio::test]
    async fn the_session_counts_the_clients_attached_to_it() {
        let session = Arc::new(ChatSession::new("s".into(), request()));
        let attachments = session.attachments();
        assert_eq!(*attachments.borrow(), 0);

        let (output, mut deltas) = mpsc::channel(4);
        let attached = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        session.publish(ChatStreamDelta::content("a")).await;
        deltas.recv().await.unwrap();
        assert_eq!(*attachments.borrow(), 1, "attached while it follows");

        drop(deltas);
        session.publish(ChatStreamDelta::content("b")).await;
        assert!(attached.await.unwrap().is_err());
        assert_eq!(*attachments.borrow(), 0, "a detached client is not counted");
    }

    #[tokio::test]
    async fn multiple_attachments_receive_identical_ordered_deltas() {
        let session = Arc::new(ChatSession::new("shared".into(), request()));
        let (first_tx, mut first_rx) = mpsc::channel(8);
        let (second_tx, mut second_rx) = mpsc::channel(8);
        let first = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, first_tx).await }
        });
        let second = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, second_tx).await }
        });
        tokio::task::yield_now().await;

        session.publish(ChatStreamDelta::reasoning("thought")).await;
        session.publish(ChatStreamDelta::content("answer")).await;
        session.finish(Ok(completion("answer"))).await;

        let first_deltas = vec![
            first_rx.recv().await.unwrap(),
            first_rx.recv().await.unwrap(),
        ];
        let second_deltas = vec![
            second_rx.recv().await.unwrap(),
            second_rx.recv().await.unwrap(),
        ];
        // Deltas carry a non-comparable agent event, so compare encodings.
        assert_eq!(
            serde_json::to_value(&first_deltas).unwrap(),
            serde_json::to_value(&second_deltas).unwrap()
        );
        assert_eq!(
            first_deltas
                .iter()
                .map(|delta| delta.cursor)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(first.await.unwrap().unwrap().content, "answer");
        assert_eq!(second.await.unwrap().unwrap().content, "answer");
    }

    #[tokio::test]
    async fn late_attachment_replays_from_cursor_without_duplicates() {
        let session = Arc::new(ChatSession::new("late".into(), request()));
        session.publish(ChatStreamDelta::content("zero")).await;
        session.publish(ChatStreamDelta::content("one")).await;
        session.finish(Ok(completion("done"))).await;

        let (output, mut deltas) = mpsc::channel(8);
        let result = session.attach(1, output).await.unwrap();
        let delta = deltas.recv().await.unwrap();
        assert_eq!(delta.cursor, 1);
        assert_eq!(delta.content, "one");
        assert!(deltas.recv().await.is_none());
        assert_eq!(result.content, "done");
    }

    #[tokio::test]
    async fn detached_client_does_not_terminate_session() {
        let session = Arc::new(ChatSession::new("survives".into(), request()));
        let (closed_output, closed_receiver) = mpsc::channel(1);
        drop(closed_receiver);
        let detached = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, closed_output).await }
        });
        tokio::task::yield_now().await;

        session
            .publish(ChatStreamDelta::content("before reconnect"))
            .await;
        assert!(matches!(
            detached.await.unwrap(),
            Err(ChatSessionError::Detached)
        ));
        assert_eq!(session.status(), ChatSessionStatus::Running);

        session
            .publish(ChatStreamDelta::content("after reconnect"))
            .await;
        session.finish(Ok(completion("complete"))).await;
        let (output, mut deltas) = mpsc::channel(8);
        let result = session.attach(0, output).await.unwrap();
        assert_eq!(deltas.recv().await.unwrap().content, "before reconnect");
        assert_eq!(deltas.recv().await.unwrap().content, "after reconnect");
        assert_eq!(result.content, "complete");
    }

    #[tokio::test]
    async fn slow_attachment_does_not_block_delta_production() {
        let session = Arc::new(ChatSession::new("slow".into(), request()));
        let (output, receiver) = mpsc::channel(1);
        let attachment = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        tokio::task::yield_now().await;

        tokio::time::timeout(Duration::from_secs(1), async {
            for index in 0..300 {
                session
                    .publish(ChatStreamDelta::content(index.to_string()))
                    .await;
            }
        })
        .await
        .expect("slow attachment must not backpressure provider production");

        drop(receiver);
        assert!(matches!(
            attachment.await.unwrap(),
            Err(ChatSessionError::Detached)
        ));
    }

    #[tokio::test]
    async fn replay_gap_is_reported_explicitly() {
        let session = ChatSession::new("bounded".into(), request());
        for index in 0..=CHAT_SESSION_REPLAY_CAPACITY {
            session
                .publish(ChatStreamDelta::content(index.to_string()))
                .await;
        }
        let (output, _receiver) = mpsc::channel(1);

        assert!(matches!(
            session.attach(0, output).await,
            Err(ChatSessionError::ReplayGap {
                requested: 0,
                oldest: 1
            })
        ));
    }

    #[tokio::test]
    async fn the_snapshot_names_the_oldest_cursor_a_late_client_can_attach_at() {
        let session = Arc::new(ChatSession::new("bounded".into(), request()));
        let empty = session.snapshot().await;
        assert_eq!((empty.oldest_cursor, empty.next_cursor), (0, 0));

        for index in 0..=CHAT_SESSION_REPLAY_CAPACITY {
            session
                .publish(ChatStreamDelta::content(index.to_string()))
                .await;
        }
        let overflowed = session.snapshot().await;
        assert_eq!(overflowed.oldest_cursor, 1);
        let retained = u64::try_from(CHAT_SESSION_REPLAY_CAPACITY).unwrap();
        assert_eq!(overflowed.next_cursor, retained + 1);

        // Attaching at the reported cursor replays what is kept, gap-free.
        let (output, mut deltas) = mpsc::channel(CHAT_SESSION_REPLAY_CAPACITY + 1);
        let attachment = tokio::spawn({
            let session = session.clone();
            async move { session.attach(overflowed.oldest_cursor, output).await }
        });
        assert_eq!(deltas.recv().await.unwrap().cursor, 1);
        assert!(session.finish(Ok(completion("done"))).await);
        assert!(attachment.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn only_the_newest_live_tail_keeps_its_text_in_replay() {
        let session = ChatSession::new("live".into(), request());
        let tail = "x".repeat(64 * 1024);
        for index in 0..8 {
            session
                .publish_event(ChatAgentEvent::ToolOutput {
                    id: "call-1".into(),
                    text: tail.clone(),
                    total_lines: index,
                })
                .await;
        }

        let (replayed, _) = session.replay_from(0).await.unwrap();
        assert_eq!(replayed.len(), 8);
        let full_tails = replayed
            .iter()
            .filter_map(|delta| match delta.event.as_deref() {
                Some(ChatAgentEvent::ToolOutput { text, .. }) if !text.is_empty() => {
                    Some(text.len())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            full_tails,
            vec![tail.len()],
            "only the newest snapshot keeps the 64 KiB tail"
        );
        // Every cursor is still present, so a late client replays gap-free.
        assert_eq!(
            replayed
                .iter()
                .map(|delta| delta.cursor)
                .collect::<Vec<_>>(),
            (0..8).collect::<Vec<_>>()
        );

        // The final result supersedes the live tail.
        session
            .publish_event(ChatAgentEvent::ToolSuccess {
                id: "call-1".into(),
                output: "done".into(),
            })
            .await;
        let (replayed, _) = session.replay_from(0).await.unwrap();
        assert!(
            replayed.iter().all(|delta| !matches!(
                delta.event.as_deref(),
                Some(ChatAgentEvent::ToolOutput { text, .. }) if !text.is_empty()
            )),
            "a finished call keeps no live tail"
        );
    }

    /// T-515: a client that joins late asks how long the run has taken, which
    /// stands still once the run has ended.
    #[tokio::test]
    async fn a_run_s_elapsed_time_stops_at_its_end() {
        let session = ChatSession::new("timed".into(), request());
        let pause = Duration::from_millis(30);
        tokio::time::sleep(pause).await;
        let running = session.snapshot().await.elapsed;
        assert!(running >= pause, "{running:?}");

        session.finish(Ok(completion("done"))).await;
        let ended = session.snapshot().await.elapsed;
        tokio::time::sleep(pause).await;

        assert!(ended >= running);
        assert_eq!(session.snapshot().await.elapsed, ended);
    }

    #[tokio::test]
    async fn finish_is_idempotent_when_called_sequentially() {
        let session = Arc::new(ChatSession::new("idempotent".into(), request()));
        let (output, _deltas) = mpsc::channel(8);
        let attachment = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        tokio::task::yield_now().await;

        assert!(session.finish(Ok(completion("first"))).await);
        assert!(!session.finish(Ok(completion("second"))).await);

        let result = attachment.await.unwrap().unwrap();
        assert_eq!(result.content, "first");
    }

    #[tokio::test]
    async fn interrupt_aborts_stored_task_and_publishes_failure_once() {
        let session = Arc::new(ChatSession::new("cancel".into(), request()));
        let handle = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(1000)).await;
        });
        session.store_task(handle).await;

        let (output, _deltas) = mpsc::channel(8);
        let attachment = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        tokio::task::yield_now().await;

        assert!(session.interrupt().await);
        assert!(!session.interrupt().await);

        let result = attachment.await.unwrap();
        assert!(result.is_err());
        assert_eq!(session.status(), ChatSessionStatus::Failed);
    }

    /// The turn's end events on `bus`, oldest first.
    async fn turn_ends(bus: &koteli_core::event::EventBus) -> Vec<(String, ChatTurnOutcome)> {
        bus.replay(koteli_core::event::EventCursor::START)
            .await
            .unwrap()
            .records
            .into_iter()
            .filter_map(|record| match record.event {
                Event::ChatTurnEnded {
                    session,
                    turn_id,
                    outcome,
                } => {
                    assert_eq!(session, "conversation");
                    Some((turn_id, outcome))
                }
                _ => None,
            })
            .collect()
    }

    fn announcing_session(id: &str, bus: &Arc<koteli_core::event::EventBus>) -> ChatSession {
        ChatSession::new(id.into(), request()).announcing(TurnAnnouncer {
            events: EventService::new(bus.clone()),
            session: "conversation".into(),
            turn_times: ChatTurnTimes::default(),
        })
    }

    #[tokio::test]
    async fn an_interrupted_turn_announces_one_interrupted_end() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = announcing_session("turn", &bus);
        session
            .store_task(tokio::spawn(async {
                tokio::time::sleep(Duration::from_secs(1000)).await;
            }))
            .await;

        assert!(session.interrupt().await);
        // The aborted turn's own late finish loses the race and stays silent.
        assert!(!session.finish(Err(ChatFailure::invalid("late"))).await);

        assert_eq!(
            turn_ends(&bus).await,
            vec![("turn".to_string(), ChatTurnOutcome::Interrupted)]
        );
    }

    /// Sets its flag when dropped, as an aborted task drops what it holds.
    struct Dropped(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn an_interrupt_aborts_a_turn_that_has_no_stop() {
        // WHY: a plain completion has no stop handle; its task must not run on.
        let aborted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let plain = ChatSession::new("plain".into(), request());
        let guard = Dropped(aborted.clone());
        plain
            .store_task(tokio::spawn(async move {
                let _guard = guard;
                std::future::pending::<()>().await;
            }))
            .await;
        assert!(plain.interrupt().await);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !aborted.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the task was aborted, not left running");
    }

    #[tokio::test]
    async fn a_finished_turn_announces_its_outcome_once() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let done = announcing_session("done", &bus);
        let failed = announcing_session("failed", &bus);

        assert!(done.finish(Ok(completion("done"))).await);
        assert!(!done.interrupt().await);
        assert!(failed.finish(Err(ChatFailure::invalid("boom"))).await);

        assert_eq!(
            turn_ends(&bus).await,
            vec![
                ("done".to_string(), ChatTurnOutcome::Completed),
                ("failed".to_string(), ChatTurnOutcome::Failed),
            ]
        );
    }

    #[tokio::test]
    async fn each_turn_is_timed_once_under_how_it_ended() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let times = ChatTurnTimes::default();
        let turn = |id: &str| {
            ChatSession::new(id.into(), request()).announcing(TurnAnnouncer {
                events: EventService::new(bus.clone()),
                session: "conversation".into(),
                turn_times: times.clone(),
            })
        };
        let (done, failed, stopped) = (turn("done"), turn("failed"), turn("stopped"));

        assert!(done.finish(Ok(completion("done"))).await);
        assert!(!done.interrupt().await);
        assert!(failed.finish(Err(ChatFailure::invalid("boom"))).await);
        assert!(stopped.interrupt().await);
        assert!(!stopped.finish(Err(ChatFailure::invalid("late"))).await);

        let counted: Vec<(&str, u64)> = times
            .snapshot()
            .into_iter()
            .map(|(outcome, histogram)| (outcome, histogram.count))
            .collect();
        assert_eq!(
            counted,
            [("completed", 1), ("failed", 1), ("interrupted", 1)]
        );
    }

    #[tokio::test]
    async fn interrupt_after_completion_is_a_no_op() {
        let session = ChatSession::new("done".into(), request());
        session.finish(Ok(completion("done"))).await;

        assert!(!session.interrupt().await);
        assert_eq!(
            session.snapshot().await.status,
            ChatSessionStatus::Completed
        );
    }

    /// A model that never answers, so a turn waits until it is stopped.
    struct SilentBackend;

    #[async_trait::async_trait]
    impl koteli_core::chat::ChatBackend for SilentBackend {
        async fn chat(
            &self,
            _: &[koteli_core::tool::ChatMessage],
            _: Option<&str>,
            _: &[koteli_core::tool::ToolDef],
        ) -> Result<koteli_core::chat::ChatResponse, koteli_core::chat::ChatFailure> {
            std::future::pending().await
        }
    }

    /// A session running an agent turn on [`SilentBackend`] whose task,
    /// once stopped, runs `end` before it ends, as `run_turn` stores and
    /// announces its end.
    async fn stoppable_turn<F>(
        end: impl FnOnce(Arc<ChatSession>) -> F + Send + 'static,
    ) -> Arc<ChatSession>
    where
        F: std::future::Future<Output = ()> + Send,
    {
        let mut agent = koteli_core::chat::ConversationalAgent::new(
            Arc::new(SilentBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        let session = Arc::new(ChatSession::new("stoppable".into(), request()));
        session.store_stop(agent.stop_handle());
        let task_session = session.clone();
        session
            .store_task(tokio::spawn(async move {
                let (tx, mut rx) = mpsc::channel(16);
                tokio::spawn(async move { while rx.recv().await.is_some() {} });
                let _ = agent.process_turn("x".into(), tx).await;
                end(task_session).await;
            }))
            .await;
        session
    }

    /// I-092 review: a second interrupt, while the first waited for the turn
    /// to keep its work, finished the session at once with the plain failure,
    /// so clients never got the turn's own end, the one naming what it kept.
    #[tokio::test]
    async fn a_second_interrupt_waits_for_the_turn_to_end_itself() {
        let own_end_won = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = own_end_won.clone();
        let session = stoppable_turn(move |session| async move {
            // The turn's end path: storing its record and transcript.
            tokio::time::sleep(Duration::from_millis(300)).await;
            let won = session
                .finish_interrupted(Err(ChatFailure::invalid(
                    "chat session interrupted: what this turn changed is kept",
                )))
                .await;
            flag.store(won, std::sync::atomic::Ordering::SeqCst);
        })
        .await;

        let (first, second) = tokio::join!(session.interrupt(), async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            session.interrupt().await
        });

        assert!(first && second, "both answer that the turn was interrupted");
        assert!(
            own_end_won.load(std::sync::atomic::Ordering::SeqCst),
            "the turn announced its own end"
        );
        let terminal = session.state.lock().await.terminal.clone();
        let Some(Err(failure)) = terminal else {
            panic!("no failure stored: {terminal:?}");
        };
        assert!(failure.to_string().contains("kept"), "{failure}");
    }

    /// I-092 review: a turn whose task panicked while an interrupt waited
    /// for it was never ended, the session left running for ever.
    #[tokio::test]
    async fn a_turn_that_fails_after_its_stop_is_still_ended() {
        let session = stoppable_turn(|_| async { panic!("the turn's end path failed") }).await;

        assert!(session.interrupt().await);

        assert_eq!(
            session.status(),
            ChatSessionStatus::Failed,
            "the turn was ended"
        );
    }
}
