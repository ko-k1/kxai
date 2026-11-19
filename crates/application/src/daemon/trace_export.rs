//! Export delegated work as OpenTelemetry traces (I-042, observability
//! design "Trace export").
//!
//! A [`TraceFold`] turns journal events, and each finished task's recorded
//! timing, into spans; [`TraceExport`] reads the journal from the cursor it
//! starts at, as the agent graph does, and posts finished spans in bounded
//! batches. It only reads what the runtime recorded: an export that is slow
//! or failing costs spans, never runtime work.
//!
//! INVARIANT: only allowlisted attributes leave the machine — ids, names of
//! models, tools, and checks, states, kinds, counts, durations, and costs.
//! No prompt, answer, tool argument or result, file content, error text,
//! task description, or target path is ever put on a span.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use koteli_infrastructure::otlp::{AttributeValue, OtlpHttpExporter, Span};
use koteli_protocol::{TaskAttempt, TaskSummary};
use koteli_shared::event::{Event, EventRecord};
use koteli_shared::id::{AgentId, TaskId};
use tokio::task::JoinHandle;
use tracing::{info, warn};

use super::events::{EventService, EventServiceError, EventStreamFilter};
use super::tasks::TaskService;

/// Most spans of each kind held open at once; a span past it is not opened.
///
/// WHY: an end event that never comes (a gap in the journal, a restart)
/// must not grow the fold without bound.
const MAX_OPEN: usize = 1_024;

/// Most finished spans waiting for export; the oldest is dropped past it.
const MAX_QUEUED: usize = 4_096;

/// Most spans in one export request.
const BATCH: usize = 512;

/// How often waiting spans are posted when fewer than a batch wait.
const PERIOD: Duration = Duration::from_secs(2);

type Attributes = Vec<(String, AttributeValue)>;

fn attr(key: &str, value: impl Into<AttributeValue>) -> (String, AttributeValue) {
    (key.to_owned(), value.into())
}

fn nanos(record: &EventRecord) -> u64 {
    record
        .timestamp
        .timestamp_nanos_opt()
        .and_then(|nanos| u64::try_from(nanos).ok())
        .unwrap_or(0)
}

fn ms_to_nanos(ms: u64) -> u64 {
    ms.saturating_mul(1_000_000)
}

fn new_trace_id() -> [u8; 16] {
    *uuid::Uuid::now_v7().as_bytes()
}

fn new_span_id() -> [u8; 8] {
    // WHY the last eight bytes: a v7 UUID's tail is random, its head a time.
    let bytes = uuid::Uuid::now_v7().into_bytes();
    let mut id = [0; 8];
    id.copy_from_slice(&bytes[8..]);
    id
}

#[derive(Debug, Clone, Copy)]
struct Context {
    trace: [u8; 16],
    span: [u8; 8],
}

struct OpenTurn {
    at: Context,
    turn_id: String,
    start: u64,
}

struct OpenAttempt {
    span: [u8; 8],
    agent: AgentId,
    start: u64,
    agent_end: Option<u64>,
}

struct OpenTask {
    at: Context,
    parent: Option<[u8; 8]>,
    start: u64,
    attempts: Vec<OpenAttempt>,
}

struct OpenAgent {
    task: String,
    at: Context,
    parent: [u8; 8],
    start: u64,
    model: Option<String>,
}

/// One agent's think loop, from `AIThinkStarted` to `AIThinkCompleted`,
/// which makes one model call per `LLMCallCompleted`.
struct OpenCall {
    /// Where the next model call starts: the think's start, the last
    /// call's end, or the last tool call's end.
    boundary: u64,
    model: String,
    /// Model calls already exported as spans of their own.
    calls: u32,
}

/// What the fold needs from the task service before it can go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Need {
    /// A task was created at this time: open its span from its summary.
    Created(TaskId, u64),
    /// A task ended at this time: close its spans from its summary.
    Finished(TaskId, u64),
}

/// Spans finished by one event, and what the fold needs next.
#[derive(Debug, Default)]
pub(crate) struct Applied {
    pub spans: Vec<Span>,
    pub need: Option<Need>,
}

/// Journal events and task summaries folded into spans.
#[derive(Default)]
pub(crate) struct TraceFold {
    /// The running turn of each chat session.
    turns: HashMap<String, OpenTurn>,
    tasks: HashMap<String, OpenTask>,
    agents: HashMap<AgentId, OpenAgent>,
    calls: HashMap<AgentId, OpenCall>,
}

impl TraceFold {
    /// Apply one journal record.
    pub(crate) fn apply(&mut self, record: &EventRecord) -> Applied {
        let at = nanos(record);
        let mut applied = Applied::default();
        match &record.event {
            Event::ChatTurnStarted { session, turn_id } => {
                if self.turns.len() < MAX_OPEN || self.turns.contains_key(session) {
                    self.turns.insert(
                        session.clone(),
                        OpenTurn {
                            at: Context {
                                trace: new_trace_id(),
                                span: new_span_id(),
                            },
                            turn_id: turn_id.clone(),
                            start: at,
                        },
                    );
                }
            }
            Event::ChatTurnEnded {
                session,
                turn_id,
                outcome,
            } => {
                if self
                    .turns
                    .get(session)
                    .is_some_and(|turn| turn.turn_id == *turn_id)
                    && let Some(turn) = self.turns.remove(session)
                {
                    applied.spans.push(Span {
                        trace_id: turn.at.trace,
                        span_id: turn.at.span,
                        parent_span_id: None,
                        name: "chat.turn".into(),
                        start_unix_nanos: turn.start,
                        end_unix_nanos: at,
                        attributes: vec![
                            attr("koteli.session", session.clone()),
                            attr("koteli.turn_id", turn_id.clone()),
                            attr("koteli.outcome", outcome.as_str()),
                        ],
                        error: !matches!(outcome, koteli_shared::event::ChatTurnOutcome::Completed),
                    });
                }
            }
            Event::TaskCreated(task_id) => applied.need = Some(Need::Created(*task_id, at)),
            Event::TaskCompleted(task_id, _) | Event::TaskFailed(task_id, _) => {
                applied.need = Some(Need::Finished(*task_id, at));
            }
            Event::AgentNodeSpawned { id, task_id, .. } => self.open_agent(*id, *task_id, at),
            Event::AgentNodeOutput { id, .. } => applied.spans.extend(self.close_agent(*id, at)),
            Event::AgentFailed(id, _) => applied.spans.extend(self.close_agent(*id, at)),
            Event::AIThinkStarted {
                agent_id, model, ..
            } => {
                if self.agents.contains_key(agent_id)
                    && (self.calls.len() < MAX_OPEN || self.calls.contains_key(agent_id))
                {
                    if let Some(agent) = self.agents.get_mut(agent_id) {
                        agent.model = Some(model.clone());
                    }
                    self.calls.insert(
                        *agent_id,
                        OpenCall {
                            boundary: at,
                            model: model.clone(),
                            calls: 0,
                        },
                    );
                }
            }
            Event::LLMCallCompleted {
                agent_id,
                telemetry,
                ..
            } => {
                if let (Some(call), Some(agent)) =
                    (self.calls.get_mut(agent_id), self.agents.get(agent_id))
                {
                    let usage = &telemetry.usage;
                    let mut attributes = vec![
                        attr("gen_ai.request.model", call.model.clone()),
                        attr("koteli.tokens", usage.legacy_total()),
                        // WHY: no event marks a call's start, so it is taken
                        // as the previous boundary in the think loop.
                        attr("koteli.timing.reconstructed", true),
                    ];
                    if let Some(input) = usage.input_tokens {
                        attributes.push(attr("gen_ai.usage.input_tokens", input));
                    }
                    if let Some(output) = usage.output_tokens {
                        attributes.push(attr("gen_ai.usage.output_tokens", output));
                    }
                    applied.spans.push(Span {
                        trace_id: agent.at.trace,
                        span_id: new_span_id(),
                        parent_span_id: Some(agent.at.span),
                        name: "model.call".into(),
                        start_unix_nanos: call.boundary,
                        end_unix_nanos: at,
                        attributes,
                        error: false,
                    });
                    call.boundary = at;
                    call.calls += 1;
                }
            }
            Event::AIThinkCompleted {
                agent_id,
                token_usage,
                ..
            } => {
                // WHY: a think whose calls reported no telemetry still shows
                // as one model.call over the whole think.
                if let (Some(call), Some(agent)) =
                    (self.calls.remove(agent_id), self.agents.get(agent_id))
                    && call.calls == 0
                {
                    applied.spans.push(Span {
                        trace_id: agent.at.trace,
                        span_id: new_span_id(),
                        parent_span_id: Some(agent.at.span),
                        name: "model.call".into(),
                        start_unix_nanos: call.boundary,
                        end_unix_nanos: at,
                        attributes: vec![
                            attr("gen_ai.request.model", call.model),
                            attr("koteli.tokens", *token_usage),
                        ],
                        error: false,
                    });
                }
            }
            Event::AgentNodeToolCall {
                id,
                tool,
                duration_ms,
                ..
            } => {
                if let Some(call) = self.calls.get_mut(id) {
                    call.boundary = call.boundary.max(at);
                }
                if let Some(agent) = self.agents.get(id) {
                    let took = ms_to_nanos(duration_ms.unwrap_or(0));
                    applied.spans.push(Span {
                        trace_id: agent.at.trace,
                        span_id: new_span_id(),
                        parent_span_id: Some(agent.at.span),
                        name: "tool.call".into(),
                        start_unix_nanos: at.saturating_sub(took),
                        end_unix_nanos: at,
                        attributes: vec![attr("koteli.tool", tool.clone())],
                        error: false,
                    });
                }
            }
            _ => {}
        }
        applied
    }

    /// Open `summary`'s task span at `at`: under its parent task's span, or
    /// the running turn of its session, or as a trace of its own.
    pub(crate) fn open_task(&mut self, summary: &TaskSummary, at: u64) {
        if self.tasks.len() >= MAX_OPEN || self.tasks.contains_key(&summary.id) {
            return;
        }
        let parent_task = summary
            .parent_id
            .as_ref()
            .and_then(|parent| self.tasks.get(parent))
            .map(|task| task.at);
        let turn = summary
            .session
            .as_ref()
            .and_then(|session| self.turns.get(session))
            .map(|turn| turn.at);
        let (trace, parent) = match parent_task.or(turn) {
            Some(context) => (context.trace, Some(context.span)),
            None => (new_trace_id(), None),
        };
        self.tasks.insert(
            summary.id.clone(),
            OpenTask {
                at: Context {
                    trace,
                    span: new_span_id(),
                },
                parent,
                start: at,
                attempts: Vec::new(),
            },
        );
    }

    fn open_agent(&mut self, agent: AgentId, task: TaskId, at: u64) {
        if self.agents.len() >= MAX_OPEN {
            return;
        }
        let Some(open) = self.tasks.get_mut(&task.to_string()) else {
            return;
        };
        let attempt = OpenAttempt {
            span: new_span_id(),
            agent,
            start: at,
            agent_end: None,
        };
        let parent = attempt.span;
        open.attempts.push(attempt);
        self.agents.insert(
            agent,
            OpenAgent {
                task: task.to_string(),
                at: Context {
                    trace: open.at.trace,
                    span: new_span_id(),
                },
                parent,
                start: at,
                model: None,
            },
        );
    }

    fn close_agent(&mut self, agent: AgentId, at: u64) -> Option<Span> {
        let open = self.agents.remove(&agent)?;
        self.calls.remove(&agent);
        if let Some(attempt) = self
            .tasks
            .get_mut(&open.task)
            .and_then(|task| task.attempts.iter_mut().find(|a| a.agent == agent))
        {
            attempt.agent_end = Some(at);
        }
        let mut attributes = vec![attr("koteli.agent_id", agent.to_string())];
        if let Some(model) = open.model {
            attributes.push(attr("koteli.model", model));
        }
        Some(Span {
            trace_id: open.at.trace,
            span_id: open.at.span,
            parent_span_id: Some(open.parent),
            name: "agent".into(),
            start_unix_nanos: open.start,
            end_unix_nanos: at,
            attributes,
            error: false,
        })
    }

    /// Close `summary`'s task at `at`: its attempts, their workflow and
    /// checks from the recorded timing, any agent still open, and the task.
    pub(crate) fn finish_task(&mut self, summary: &TaskSummary, at: u64) -> Vec<Span> {
        let Some(task) = self.tasks.remove(&summary.id) else {
            return Vec::new();
        };
        let mut spans = Vec::new();
        let recorded: &[TaskAttempt] = summary
            .timing
            .as_ref()
            .map_or(&[], |timing| timing.attempts.as_slice());
        for (index, attempt) in task.attempts.iter().enumerate() {
            let agent_end = match attempt.agent_end {
                Some(end) => end,
                None => {
                    spans.extend(self.close_agent(attempt.agent, at));
                    at
                }
            };
            let timing = recorded.get(index);
            let workflow = timing
                .and_then(|timing| timing.workflow_ms)
                .map(ms_to_nanos);
            let end = workflow.map_or(agent_end, |took| agent_end.saturating_add(took));
            if let (Some(took), Some(timing)) = (workflow, timing) {
                let workflow_span = new_span_id();
                spans.push(Span {
                    trace_id: task.at.trace,
                    span_id: workflow_span,
                    parent_span_id: Some(attempt.span),
                    name: "workflow".into(),
                    start_unix_nanos: agent_end,
                    end_unix_nanos: agent_end.saturating_add(took),
                    attributes: Vec::new(),
                    error: false,
                });
                // WHY end to end: validation runs its checks one after
                // another and records only their durations.
                let mut start = agent_end;
                for check in &timing.checks {
                    let took = ms_to_nanos(check.duration_ms.unwrap_or(0));
                    spans.push(Span {
                        trace_id: task.at.trace,
                        span_id: new_span_id(),
                        parent_span_id: Some(workflow_span),
                        name: "check".into(),
                        start_unix_nanos: start,
                        end_unix_nanos: start.saturating_add(took),
                        attributes: vec![
                            attr("koteli.check", check.name.clone()),
                            attr("koteli.status", check.status.clone()),
                            attr("koteli.timed_out", check.timed_out),
                            attr("koteli.timing.reconstructed", true),
                        ],
                        error: check.status == "failed",
                    });
                    start = start.saturating_add(took);
                }
            }
            spans.push(attempt_span(&task, attempt, index, timing, end));
        }
        let mut attributes = vec![
            attr("koteli.task_id", summary.id.clone()),
            attr("koteli.kind", summary.kind.clone()),
            attr("koteli.state", summary.state.clone()),
            attr(
                "koteli.risk",
                summary.risk.clone().unwrap_or_else(|| "low".into()),
            ),
        ];
        if let Some(plan) = &summary.plan {
            attributes.push(attr("koteli.mode", plan.mode.clone()));
        }
        if let Some(verification) = &summary.verification {
            attributes.push(attr("koteli.verification", verification.clone()));
        }
        spans.push(Span {
            trace_id: task.at.trace,
            span_id: task.at.span,
            parent_span_id: task.parent,
            name: "task".into(),
            start_unix_nanos: task.start,
            end_unix_nanos: at,
            attributes,
            error: summary.state == "Failed",
        });
        spans
    }
}

fn attempt_span(
    task: &OpenTask,
    attempt: &OpenAttempt,
    index: usize,
    timing: Option<&TaskAttempt>,
    end: u64,
) -> Span {
    let mut attributes: Attributes = vec![attr("koteli.attempt", (index + 1) as u64)];
    let mut error = false;
    if let Some(timing) = timing {
        attributes.push(attr("koteli.outcome", timing.outcome.clone()));
        error = timing.outcome == "failed";
        if let Some(failure) = &timing.failure {
            attributes.push(attr("koteli.failure", failure.clone()));
        }
        if timing.human_wait_ms > 0 {
            attributes.push(attr("koteli.human_wait_ms", timing.human_wait_ms));
        }
        if let Some(usage) = &timing.usage {
            attributes.push(attr("gen_ai.usage.input_tokens", usage.input_tokens));
            attributes.push(attr("gen_ai.usage.output_tokens", usage.output_tokens));
        }
        if let Some(cost) = &timing.cost {
            attributes.push(attr("koteli.cost_usd", cost.micro_usd as f64 / 1e6));
        }
    }
    Span {
        trace_id: task.at.trace,
        span_id: attempt.span,
        parent_span_id: Some(task.at.span),
        name: "attempt".into(),
        start_unix_nanos: attempt.start,
        end_unix_nanos: end,
        attributes,
        error,
    }
}

/// Spans exported and dropped since the daemon started.
#[derive(Debug, Default)]
pub struct TraceCounts {
    exported: AtomicU64,
    dropped: AtomicU64,
}

impl TraceCounts {
    /// `(exported, dropped)`.
    pub fn get(&self) -> (u64, u64) {
        (
            self.exported.load(Ordering::Relaxed),
            self.dropped.load(Ordering::Relaxed),
        )
    }
}

/// The daemon's trace exporter: one reader of the journal, owned by the
/// daemon application and stopped when it drops.
pub struct TraceExport {
    counts: Arc<TraceCounts>,
    task: JoinHandle<()>,
}

impl TraceExport {
    /// Start exporting events from now on to `exporter`.
    pub fn start(events: EventService, tasks: TaskService, exporter: OtlpHttpExporter) -> Self {
        Self::start_every(events, tasks, exporter, PERIOD)
    }

    /// [`Self::start`], posting waiting spans every `period`.
    pub(crate) fn start_every(
        events: EventService,
        tasks: TaskService,
        exporter: OtlpHttpExporter,
        period: Duration,
    ) -> Self {
        let counts = Arc::new(TraceCounts::default());
        info!(url = exporter.url(), "exporting traces over OTLP/HTTP");
        let task = tokio::spawn(run(events, tasks, exporter, counts.clone(), period));
        Self { counts, task }
    }

    /// Spans exported and dropped so far.
    pub fn counts(&self) -> (u64, u64) {
        self.counts.get()
    }
}

impl Drop for TraceExport {
    fn drop(&mut self) {
        // WHY abort: the reader holds no state anyone else needs, and spans
        // still waiting at shutdown are the bounded loss the design accepts.
        self.task.abort();
    }
}

struct Exporting {
    exporter: OtlpHttpExporter,
    counts: Arc<TraceCounts>,
    queue: VecDeque<Span>,
    failing: bool,
}

impl Exporting {
    fn push(&mut self, spans: Vec<Span>) {
        for span in spans {
            if self.queue.len() == MAX_QUEUED {
                self.queue.pop_front();
                self.counts.dropped.fetch_add(1, Ordering::Relaxed);
            }
            self.queue.push_back(span);
        }
    }

    async fn flush(&mut self) {
        while !self.queue.is_empty() {
            let take = self.queue.len().min(BATCH);
            let batch: Vec<Span> = self.queue.drain(..take).collect();
            match self.exporter.export(&batch).await {
                Ok(()) => {
                    self.counts
                        .exported
                        .fetch_add(batch.len() as u64, Ordering::Relaxed);
                    self.failing = false;
                }
                Err(error) => {
                    self.counts
                        .dropped
                        .fetch_add(batch.len() as u64, Ordering::Relaxed);
                    // WHY once per streak: a collector that is down would
                    // otherwise log every couple of seconds.
                    if !self.failing {
                        warn!(%error, "trace export failed; dropping spans until it recovers");
                    }
                    self.failing = true;
                    return;
                }
            }
        }
    }
}

async fn run(
    events: EventService,
    tasks: TaskService,
    exporter: OtlpHttpExporter,
    counts: Arc<TraceCounts>,
    period: Duration,
) {
    // WHY from now: an export that started at cursor 0 would send every
    // trace the journal still holds again at each daemon start.
    let mut from = events.next_cursor().await;
    let mut fold = TraceFold::default();
    let mut out = Exporting {
        exporter,
        counts,
        queue: VecDeque::new(),
        failing: false,
    };
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let mut stream = match events
            .subscribe_internal(EventStreamFilter::All, Some(from))
            .await
        {
            Ok(stream) => stream,
            Err(EventServiceError::Gap(gap)) => {
                from = gap.oldest_available_cursor.max(from);
                continue;
            }
            Err(EventServiceError::Internal(message)) => {
                warn!(%message, "trace export stopped: event stream failed");
                return;
            }
        };
        loop {
            // WHY select is safe here: `EventStream::recv` changes its state
            // only synchronously after each await completes, so a tick that
            // cancels it loses no event.
            tokio::select! {
                received = stream.recv() => match received {
                    Ok(Some(event)) => {
                        from = event.cursor + 1;
                        let applied = fold.apply(&event.record);
                        out.push(applied.spans);
                        match applied.need {
                            Some(Need::Created(task_id, at)) => {
                                if let Ok(summary) = tasks.get_task(task_id).await {
                                    fold.open_task(&summary, at);
                                }
                            }
                            Some(Need::Finished(task_id, at)) => {
                                if let Ok(summary) = tasks.get_task(task_id).await {
                                    out.push(fold.finish_task(&summary, at));
                                }
                            }
                            None => {}
                        }
                        if out.queue.len() >= BATCH {
                            out.flush().await;
                        }
                    }
                    Ok(None) => {
                        out.flush().await;
                        return;
                    }
                    Err(EventServiceError::Gap(gap)) => {
                        from = gap.oldest_available_cursor.max(from);
                        break;
                    }
                    Err(EventServiceError::Internal(message)) => {
                        warn!(%message, "trace export stopped: event stream failed");
                        return;
                    }
                },
                _ = tick.tick() => out.flush().await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::context::{LlmCallTelemetry, LlmUsage};
    use koteli_shared::id::EventId;

    use super::*;

    fn record(event: Event) -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: chrono::Utc::now(),
            agent_id: None,
            event,
            reasoning: None,
            parent_id: None,
        }
    }

    fn summary(id: TaskId, parent: Option<TaskId>, session: Option<&str>) -> TaskSummary {
        TaskSummary {
            id: id.to_string(),
            kind: "implement".into(),
            state: "Merged".into(),
            parent_id: parent.map(|parent| parent.to_string()),
            session: session.map(str::to_owned),
            ..TaskSummary::default()
        }
    }

    fn named<'a>(spans: &'a [Span], name: &str) -> &'a Span {
        spans
            .iter()
            .find(|span| span.name == name)
            .unwrap_or_else(|| panic!("a {name} span in {spans:?}"))
    }

    #[test]
    fn a_sub_task_nests_under_its_parent_task_in_the_turns_trace() {
        let mut fold = TraceFold::default();
        fold.apply(&record(Event::ChatTurnStarted {
            session: "chat-1".into(),
            turn_id: "turn-1".into(),
        }));
        let (parent, child) = (TaskId::new(), TaskId::new());
        fold.open_task(&summary(parent, None, Some("chat-1")), 10);
        fold.open_task(&summary(child, Some(parent), Some("chat-1")), 20);

        let child_spans = fold.finish_task(&summary(child, Some(parent), Some("chat-1")), 30);
        let parent_spans = fold.finish_task(&summary(parent, None, Some("chat-1")), 40);
        let turn = fold.apply(&record(Event::ChatTurnEnded {
            session: "chat-1".into(),
            turn_id: "turn-1".into(),
            outcome: koteli_shared::event::ChatTurnOutcome::Completed,
        }));

        let (child_task, parent_task, turn) = (
            named(&child_spans, "task"),
            named(&parent_spans, "task"),
            named(&turn.spans, "chat.turn"),
        );
        assert_eq!(child_task.parent_span_id, Some(parent_task.span_id));
        assert_eq!(parent_task.parent_span_id, Some(turn.span_id));
        assert_eq!(child_task.trace_id, turn.trace_id);
        assert_eq!(parent_task.trace_id, turn.trace_id);
    }

    #[test]
    fn each_model_call_of_an_agent_is_a_span_of_its_own() {
        let at = |nanos: i64, event| EventRecord {
            timestamp: chrono::DateTime::from_timestamp_nanos(nanos),
            ..record(event)
        };
        let call = |input, output| LlmCallTelemetry {
            manifest: Default::default(),
            usage: LlmUsage {
                input_tokens: Some(input),
                output_tokens: Some(output),
                ..LlmUsage::default()
            },
        };
        let mut fold = TraceFold::default();
        let (task, agent) = (TaskId::new(), AgentId::new());
        fold.open_task(&summary(task, None, None), 100);
        let mut spans = Vec::new();
        for record in [
            at(
                100,
                Event::AgentNodeSpawned {
                    id: agent,
                    parent_id: None,
                    label: "worker".into(),
                    task_id: task,
                },
            ),
            at(
                110,
                Event::AIThinkStarted {
                    agent_id: agent,
                    task_id: task,
                    model: "stub".into(),
                },
            ),
            at(
                200,
                Event::LLMCallCompleted {
                    agent_id: agent,
                    task_id: task,
                    telemetry: call(10, 5),
                },
            ),
            at(
                260,
                Event::AgentNodeToolCall {
                    id: agent,
                    task_id: task,
                    tool: "write_file".into(),
                    args: String::new(),
                    result: String::new(),
                    duration_ms: None,
                },
            ),
            at(
                400,
                Event::LLMCallCompleted {
                    agent_id: agent,
                    task_id: task,
                    telemetry: call(12, 7),
                },
            ),
            at(
                410,
                Event::AIThinkCompleted {
                    agent_id: agent,
                    task_id: task,
                    token_usage: 34,
                    latency_ms: 300,
                    model: "stub".into(),
                },
            ),
        ] {
            spans.extend(fold.apply(&record).spans);
        }

        let calls: Vec<_> = spans.iter().filter(|s| s.name == "model.call").collect();
        let tokens = |span: &Span, key: &str| {
            span.attributes
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(calls.len(), 2, "one span per model call: {calls:?}");
        assert_eq!(
            (calls[0].start_unix_nanos, calls[0].end_unix_nanos),
            (110, 200)
        );
        assert_eq!(
            (calls[1].start_unix_nanos, calls[1].end_unix_nanos),
            (260, 400)
        );
        assert_eq!(
            tokens(calls[0], "gen_ai.usage.input_tokens"),
            Some(AttributeValue::Int(10))
        );
        assert_eq!(
            tokens(calls[1], "gen_ai.usage.output_tokens"),
            Some(AttributeValue::Int(7))
        );
        assert_eq!(
            tokens(calls[1], "koteli.timing.reconstructed"),
            Some(AttributeValue::Bool(true))
        );
        assert_eq!(
            tokens(calls[0], "koteli.tokens"),
            Some(AttributeValue::Int(15)),
            "each call's own total, not the think's"
        );
    }

    #[test]
    fn a_think_with_no_reported_call_is_one_model_call_span() {
        let mut fold = TraceFold::default();
        let (task, agent) = (TaskId::new(), AgentId::new());
        fold.open_task(&summary(task, None, None), 100);
        let spans: Vec<Span> = [
            Event::AgentNodeSpawned {
                id: agent,
                parent_id: None,
                label: "worker".into(),
                task_id: task,
            },
            Event::AIThinkStarted {
                agent_id: agent,
                task_id: task,
                model: "stub".into(),
            },
            Event::AIThinkCompleted {
                agent_id: agent,
                task_id: task,
                token_usage: 34,
                latency_ms: 300,
                model: "stub".into(),
            },
        ]
        .into_iter()
        .flat_map(|event| fold.apply(&record(event)).spans)
        .collect();

        let calls: Vec<_> = spans.iter().filter(|s| s.name == "model.call").collect();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(
            calls[0]
                .attributes
                .contains(&("koteli.tokens".to_owned(), AttributeValue::Int(34)))
        );
    }

    #[test]
    fn a_task_with_no_running_turn_starts_a_trace_of_its_own() {
        let mut fold = TraceFold::default();
        let (first, second) = (TaskId::new(), TaskId::new());
        fold.open_task(&summary(first, None, Some("chat-1")), 10);
        fold.open_task(&summary(second, None, None), 10);

        let first = fold.finish_task(&summary(first, None, Some("chat-1")), 20);
        let second = fold.finish_task(&summary(second, None, None), 20);

        assert_eq!(named(&first, "task").parent_span_id, None);
        assert_ne!(
            named(&first, "task").trace_id,
            named(&second, "task").trace_id
        );
    }

    #[test]
    fn an_end_without_a_start_exports_nothing() {
        let mut fold = TraceFold::default();
        let task = TaskId::new();
        assert!(fold.finish_task(&summary(task, None, None), 10).is_empty());
        let ended = fold.apply(&record(Event::ChatTurnEnded {
            session: "chat-1".into(),
            turn_id: "turn-1".into(),
            outcome: koteli_shared::event::ChatTurnOutcome::Failed,
        }));
        assert!(ended.spans.is_empty());
    }

    #[test]
    fn a_full_queue_drops_its_oldest_span_and_counts_it() {
        let counts = Arc::new(TraceCounts::default());
        let mut out = Exporting {
            exporter: OtlpHttpExporter::new("http://127.0.0.1:9").unwrap(),
            counts: counts.clone(),
            queue: VecDeque::new(),
            failing: false,
        };
        let span = |start| Span {
            trace_id: [1; 16],
            span_id: [2; 8],
            parent_span_id: None,
            name: "tool.call".into(),
            start_unix_nanos: start,
            end_unix_nanos: start,
            attributes: Vec::new(),
            error: false,
        };

        out.push((0..MAX_QUEUED as u64 + 3).map(span).collect());

        assert_eq!(out.queue.len(), MAX_QUEUED);
        assert_eq!(out.queue.front().map(|s| s.start_unix_nanos), Some(3));
        assert_eq!(counts.get(), (0, 3));
    }
}
