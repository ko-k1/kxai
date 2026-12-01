use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use koteli_shared::context::truncate_chars;
use koteli_shared::error::{AgentError, SystemError, TaskError};
use koteli_shared::event::Event;
use koteli_shared::id::{AgentId, CommitId, TaskId};
use koteli_shared::message::Message;
use koteli_shared::task::{Task, TaskState};
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{error, info, warn};

use koteli_shared::lifecycle::LifecycleState;

use crate::agent::{AgentOutput, BehaviorFactory};
use crate::authority::{Authority, AuthorityError, Role, SpawnLimits};
use crate::event::EventBus;
use crate::execution::{CheckpointStore, ExecutionStore, TaskRecord, TaskRecordStore};
use crate::message::{Mailbox, WaitClock};
use crate::repository::WorkspaceRepository;
use crate::scheduler::{Scheduler, SchedulerError};
use crate::snapshot_pins::CommittedFile;
use crate::task::TaskStateMachine;
use crate::usage::{AttemptUsage, UsageTally};
use crate::validation::ValidationResult;
use crate::workflow::{WorkflowDriver, WorkflowResult};
use outcome::{ChangedFile, StaleBy};

const RUNTIME_CHANNEL_CAPACITY: usize = 256;

mod agent_lifecycle;
mod assumptions;
mod cancel;
mod dispatch;
mod lifecycle;
mod outcome;
mod steers;
mod submit;
mod timing;

pub use timing::{AttemptOutcome, AttemptTiming, FailureKind, TaskTiming};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuntimeError {
    #[error("runtime is not available")]
    Unavailable,
    #[error("runtime dropped a command response")]
    ResponseDropped,
    #[error("task {task_id} cannot be submitted from state {state:?}")]
    InvalidSubmissionState { task_id: TaskId, state: TaskState },
    #[error(transparent)]
    Scheduler(#[from] SchedulerError),
    #[error("task {0} was not found")]
    TaskNotFound(TaskId),
    #[error("task {task_id} is already terminal in state {state:?}")]
    TaskAlreadyTerminal { task_id: TaskId, state: TaskState },
    #[error("task {0} has crossed the workflow commit boundary")]
    CommitInProgress(TaskId),
    #[error("agent {0} was not found")]
    AgentNotFound(AgentId),
    #[error("agent {0} mailbox is full")]
    AgentMailboxFull(AgentId),
    #[error("agent {0} mailbox is closed")]
    AgentMailboxClosed(AgentId),
    #[error("child task {task_id} owner {actual:?} does not match submitting agent {expected}")]
    InvalidChildOwner {
        task_id: TaskId,
        expected: AgentId,
        actual: Option<AgentId>,
    },
    #[error("child task {0} may depend only on tasks its parent agent submitted")]
    ChildTaskHasDependencies(TaskId),
    #[error("child task {task_id} is outside its parent's authority: {source}")]
    ChildOutsideAuthority {
        task_id: TaskId,
        source: AuthorityError,
    },
    #[error("runtime invariant failed: {0}")]
    Invariant(String),
}

#[derive(Debug, Clone)]
pub struct RuntimeSnapshot {
    tasks: HashMap<TaskId, Task>,
    running_agents: HashMap<AgentId, TaskId>,
    agent_mailbox_count: usize,
    queued_count: usize,
    running_count: usize,
    checks: HashMap<TaskId, Vec<ValidationResult>>,
    committed: HashMap<TaskId, Vec<CommittedFile>>,
    timing: HashMap<TaskId, TaskTiming>,
    /// What each task's running attempt has spent so far.
    live_usage: HashMap<TaskId, AttemptUsage>,
    /// Each queued task's score, part by part (I-057 S3).
    scores: HashMap<TaskId, crate::scheduler::ScoreParts>,
    /// Who each queued task waits on, and why (I-057 S4).
    waits: Vec<crate::scheduler::Wait>,
}

impl RuntimeSnapshot {
    /// What `task_id` and every task under it spent, one entry per attempt:
    /// an ended attempt's recorded usage, and a running attempt's spend so
    /// far.
    pub fn spent_under(&self, task_id: TaskId) -> Vec<AttemptUsage> {
        let mut spent = Vec::new();
        let mut pending = vec![task_id];
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            // WHY: a parent cycle in a broken record must not loop forever.
            if !seen.insert(id) {
                continue;
            }
            let attempts = self
                .timing
                .get(&id)
                .map_or(&[][..], |timing| &timing.attempts);
            for attempt in attempts {
                match (&attempt.usage, attempt.outcome) {
                    (Some(usage), _) => spent.push(usage.clone()),
                    (None, AttemptOutcome::Running) => {
                        spent.extend(self.live_usage.get(&id).cloned());
                    }
                    (None, _) => {}
                }
            }
            pending.extend(
                self.tasks
                    .values()
                    .filter(|task| task.parent == Some(id))
                    .map(|task| task.id),
            );
        }
        spent
    }

    /// Where `task_id`'s time went so far; `None` before it was dispatched
    /// or for a task this runtime never ran.
    pub fn timing(&self, task_id: TaskId) -> Option<&TaskTiming> {
        self.timing.get(&task_id)
    }

    /// Who each queued task waits on, and why.
    pub fn waits(&self) -> &[crate::scheduler::Wait] {
        &self.waits
    }

    /// Every queued task's score.
    pub fn scores(&self) -> &HashMap<TaskId, crate::scheduler::ScoreParts> {
        &self.scores
    }

    /// `task_id`'s score while it is queued.
    pub fn score(&self, task_id: TaskId) -> Option<crate::scheduler::ScoreParts> {
        self.scores.get(&task_id).copied()
    }

    /// The checks the system ran on `task_id`'s latest validated attempt;
    /// empty when none ran.
    pub fn checks(&self, task_id: TaskId) -> &[ValidationResult] {
        self.checks.get(&task_id).map_or(&[], Vec::as_slice)
    }

    /// The files `task_id`'s commit changed, with the hash each held after
    /// it; empty when it committed nothing.
    pub fn committed(&self, task_id: TaskId) -> &[CommittedFile] {
        self.committed.get(&task_id).map_or(&[], Vec::as_slice)
    }

    pub fn tasks(&self) -> &HashMap<TaskId, Task> {
        &self.tasks
    }

    pub fn task(&self, task_id: TaskId) -> Option<&Task> {
        self.tasks.get(&task_id)
    }

    pub fn running_agents(&self) -> &HashMap<AgentId, TaskId> {
        &self.running_agents
    }

    pub fn agent_mailbox_count(&self) -> usize {
        self.agent_mailbox_count
    }

    pub fn queued_count(&self) -> usize {
        self.queued_count
    }

    pub fn running_count(&self) -> usize {
        self.running_count
    }
}

#[derive(Clone)]
pub struct RuntimeHandle {
    cmd_tx: mpsc::Sender<RuntimeCommand>,
}

impl RuntimeHandle {
    pub async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError> {
        self.submit(task, None).await
    }

    /// Submit child work for a running orchestration agent.
    ///
    /// The runtime keeps the parent visible as running but lets it yield its
    /// bounded execution capacity while it waits for child outcomes.
    pub async fn submit_child_task(
        &self,
        parent_agent: AgentId,
        task: Task,
    ) -> Result<TaskId, RuntimeError> {
        self.submit(task, Some(parent_agent)).await
    }

    async fn submit(
        &self,
        task: Task,
        yielding_agent: Option<AgentId>,
    ) -> Result<TaskId, RuntimeError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.cmd_tx
            .send(RuntimeCommand::SubmitTask {
                task: Box::new(task),
                yielding_agent,
                reply: reply_tx,
            })
            .await
            .map_err(|_| RuntimeError::Unavailable)?;
        reply_rx.await.map_err(|_| RuntimeError::ResponseDropped)?
    }

    pub async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.cmd_tx
            .send(RuntimeCommand::CancelTask {
                task_id,
                reply: Some(reply_tx),
            })
            .await
            .map_err(|_| RuntimeError::Unavailable)?;
        reply_rx.await.map_err(|_| RuntimeError::ResponseDropped)?
    }

    pub async fn snapshot(&self) -> Result<RuntimeSnapshot, RuntimeError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.cmd_tx
            .send(RuntimeCommand::Snapshot { reply: reply_tx })
            .await
            .map_err(|_| RuntimeError::Unavailable)?;
        reply_rx.await.map_err(|_| RuntimeError::ResponseDropped)
    }

    pub async fn send_to_agent(
        &self,
        agent_id: AgentId,
        message: Message,
    ) -> Result<(), RuntimeError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.cmd_tx
            .send(RuntimeCommand::SendToAgent {
                agent_id,
                message: Box::new(message),
                reply: reply_tx,
            })
            .await
            .map_err(|_| RuntimeError::Unavailable)?;
        reply_rx.await.map_err(|_| RuntimeError::ResponseDropped)?
    }

    /// Tell running task workers whose reads `files` made stale, as after
    /// a task's commit: chat `session`'s turn committed them.
    pub async fn chat_committed(
        &self,
        session: String,
        files: Vec<crate::snapshot_pins::CommittedFile>,
    ) -> Result<(), RuntimeError> {
        self.cmd_tx
            .send(RuntimeCommand::ChatCommitted { session, files })
            .await
            .map_err(|_| RuntimeError::Unavailable)
    }

    pub async fn shutdown(&self) -> Result<(), RuntimeError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.cmd_tx
            .send(RuntimeCommand::Shutdown {
                reply: Some(reply_tx),
            })
            .await
            .map_err(|_| RuntimeError::Unavailable)?;
        reply_rx.await.map_err(|_| RuntimeError::ResponseDropped)
    }
}

enum RuntimeCommand {
    SubmitTask {
        task: Box<Task>,
        yielding_agent: Option<AgentId>,
        reply: oneshot::Sender<Result<TaskId, RuntimeError>>,
    },
    CancelTask {
        task_id: TaskId,
        reply: Option<oneshot::Sender<Result<(), RuntimeError>>>,
    },
    Snapshot {
        reply: oneshot::Sender<RuntimeSnapshot>,
    },
    SendToAgent {
        agent_id: AgentId,
        message: Box<Message>,
        reply: oneshot::Sender<Result<(), RuntimeError>>,
    },
    ChatCommitted {
        session: String,
        files: Vec<crate::snapshot_pins::CommittedFile>,
    },
    Shutdown {
        reply: Option<oneshot::Sender<()>>,
    },
}

#[async_trait::async_trait]
impl crate::snapshot_pins::CommitListener for RuntimeHandle {
    async fn chat_committed(
        &self,
        session: String,
        files: Vec<crate::snapshot_pins::CommittedFile>,
    ) {
        // WHY only logged: the chat turn's commit has landed; a stopped
        // runtime has no running workers left to tell.
        if let Err(error) = RuntimeHandle::chat_committed(self, session, files).await {
            warn!("chat commit not announced to the runtime: {error}");
        }
    }
}

enum RuntimeOutcome {
    AgentCompleted {
        output: AgentOutput,
        run: AgentRun,
    },
    AgentFailed {
        task_id: TaskId,
        agent_id: AgentId,
        error: SystemError,
        /// What ended the attempt when `error`'s type does not tell.
        kind: Option<FailureKind>,
        run: AgentRun,
    },
    WorkflowFinished {
        task_id: TaskId,
        agent_id: AgentId,
        result: Result<WorkflowResult, SystemError>,
        elapsed: Duration,
        /// The files the proposal changes, which a commit announces.
        changed: Vec<ChangedFile>,
    },
    /// A task suspended for an unavailable provider is due to try again.
    SuspensionEnded {
        task_id: TaskId,
    },
}

impl RuntimeOutcome {
    fn task_id(&self) -> TaskId {
        match self {
            Self::AgentCompleted { output, .. } => output.task_id,
            Self::AgentFailed { task_id, .. }
            | Self::WorkflowFinished { task_id, .. }
            | Self::SuspensionEnded { task_id } => *task_id,
        }
    }
}

/// One task's suspension for an unavailable provider.
#[derive(Debug, Clone, Copy)]
struct Suspension {
    /// When it was first suspended; the limit counts from here.
    since: Instant,
    /// When its current suspension began, or `None` while it runs again.
    at: Option<Instant>,
}

/// How a task suspended for an unavailable provider tries again
/// (ADR-0017 Decision 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuspensionLimits {
    /// The wait before each new try; the try's first model call is the probe.
    pub retry_after: Duration,
    /// How long after the first suspension a task stops trying and fails.
    pub limit: Duration,
}

impl Default for SuspensionLimits {
    fn default() -> Self {
        Self {
            retry_after: Duration::from_secs(60),
            limit: Duration::from_secs(30 * 60),
        }
    }
}

/// How long one agent ran and what it spent, measured by the task that ran
/// it.
#[derive(Debug, Clone)]
struct AgentRun {
    elapsed: Duration,
    human_wait: Duration,
    usage: crate::usage::AttemptUsage,
    questions: Vec<crate::human_question::AskedQuestion>,
    assumptions: Vec<crate::assumption::Assumption>,
}

pub struct Runtime {
    event_bus: Arc<EventBus>,
    scheduler: Arc<RwLock<Scheduler>>,
    workflow_driver: Arc<dyn WorkflowDriver>,
    behavior_factory: Arc<dyn BehaviorFactory>,
    cmd_tx: mpsc::Sender<RuntimeCommand>,
    cmd_rx: mpsc::Receiver<RuntimeCommand>,
    outcome_tx: mpsc::Sender<RuntimeOutcome>,
    outcome_rx: mpsc::Receiver<RuntimeOutcome>,
    tasks: Arc<RwLock<HashMap<TaskId, Task>>>,
    running_agents: Arc<RwLock<HashMap<AgentId, TaskId>>>,
    /// The authority of each running agent whose behavior holds one.
    agent_authority: Arc<RwLock<HashMap<AgentId, Authority>>>,
    /// The overlay of each running agent whose behavior reads through one,
    /// checked against every other task's commit.
    agent_reads: Arc<RwLock<HashMap<AgentId, Arc<WorkspaceRepository>>>>,
    spawn_limits: SpawnLimits,
    retry_counts: Arc<RwLock<HashMap<TaskId, u8>>>,
    /// Each task's checks from its latest validated attempt: evidence the
    /// system recorded, kept as long as the task itself (ADR-0013, AO5).
    task_checks: Arc<RwLock<HashMap<TaskId, Vec<ValidationResult>>>>,
    /// The files each merged task's commit changed, with the hash each held
    /// after it, so a later read can tell when they changed (`STALE`).
    task_committed: Arc<RwLock<HashMap<TaskId, Vec<CommittedFile>>>>,
    /// The commit that merged each task, which its record keeps (I-061 S4).
    task_commits: Arc<RwLock<HashMap<TaskId, String>>>,
    /// Where each task's time went, attempt by attempt.
    task_timing: Arc<RwLock<HashMap<TaskId, TaskTiming>>>,
    /// The sum each running attempt adds its model calls to.
    live_usage: Arc<RwLock<HashMap<TaskId, UsageTally>>>,
    /// What each task's running attempt has assumed so far (I-077).
    live_assumptions: Arc<RwLock<HashMap<TaskId, crate::assumption::AssumptionTally>>>,
    /// The lifecycle of each agent still running or waiting.
    agent_lifecycles: HashMap<AgentId, agent_lifecycle::TrackedAgent>,
    /// Where lifecycle snapshots are saved; none keeps them in memory only.
    execution_store: Option<Arc<dyn ExecutionStore>>,
    /// Where each unfinished task's record is kept; none keeps nothing.
    task_store: Option<Arc<dyn TaskRecordStore>>,
    /// Where workers' checkpoints are kept; the runtime removes a task's
    /// when it ends, unless a daemon stop interrupted it.
    checkpoint_store: Option<Arc<dyn CheckpointStore>>,
    /// Where each finished task's usage is appended.
    usage_log: Option<Arc<dyn crate::execution::UsageLog>>,
    /// The world's version, recorded on each attempt (I-056 S3).
    world_clock: Option<Arc<dyn crate::world::WorldClock>>,
    /// Where assumptions are revalidated against and their invalidations
    /// recorded (I-077 S3); none leaves them as stated.
    assumption_world: Option<Arc<dyn crate::assumption::AssumptionWorld>>,
    /// The task records a previous run left, restored when the runtime
    /// starts.
    previous: Vec<TaskRecord>,
    /// Set while shutdown cancels the tasks still unfinished.
    stopping: bool,
    snapshot_writer: Option<agent_lifecycle::SnapshotWriter>,
    agent_mailboxes: Arc<RwLock<HashMap<AgentId, mpsc::Sender<Message>>>>,
    task_started_at: HashMap<TaskId, Instant>,
    committing_tasks: HashSet<TaskId>,
    /// Tasks whose next attempt continues the last one, kept with its
    /// checkpoint: its change failed only because files it read changed.
    continuing: HashSet<TaskId>,
    /// Tasks suspended for an unavailable provider (ADR-0017 Decision 4).
    suspensions: HashMap<TaskId, Suspension>,
    /// Tasks already moved to a larger context window once (I-053 S2).
    context_rerouted: HashSet<TaskId>,
    /// Tasks whose stalled attempt already continued on a stronger tier
    /// (I-075 S2): once per task.
    stall_rerouted: HashSet<TaskId>,
    /// How often a suspended task tries again, and for how long.
    suspension_limits: SuspensionLimits,
    /// The timers that wake suspended tasks; aborted at shutdown.
    suspension_timers: JoinSet<()>,
    agent_tasks: JoinSet<()>,
    workflow_tasks: JoinSet<()>,
}

impl Runtime {
    async fn transition_task(&self, task_id: TaskId, next: TaskState) -> Result<(), SystemError> {
        let mut tasks = self.tasks.write().await;
        let task = tasks.get_mut(&task_id).ok_or_else(|| {
            SystemError::Internal(format!("task {task_id} is missing from runtime state"))
        })?;
        TaskStateMachine::transition(task, next).map_err(SystemError::Task)
    }

    async fn task_state(&self, task_id: TaskId) -> Option<TaskState> {
        self.tasks.read().await.get(&task_id).map(|task| task.state)
    }

    async fn publish_event(
        &self,
        event: Event,
        agent_id: Option<AgentId>,
        reasoning: Option<String>,
    ) {
        self.record_task(&event).await;
        self.log_usage(&event).await;
        self.forget_checkpoint(&event).await;
        if let Err(error) = self
            .event_bus
            .publish(event, agent_id, reasoning, None)
            .await
        {
            error!("failed to publish runtime observation event: {error}");
        }
    }
}

impl Runtime {
    /// Keep the record of the task `event` concerns: saved when it is
    /// created or dispatched, and saved with its checks and timing when it
    /// ends.
    ///
    /// WHY from the events: every registration publishes `TaskCreated` and
    /// every ending `TaskCompleted` or `TaskFailed`, so no path that changes
    /// a task can skip its record.
    async fn record_task(&self, event: &Event) {
        let (Some(writer), true) = (&self.snapshot_writer, self.task_store.is_some()) else {
            return;
        };
        let command = match event {
            Event::TaskCreated(task_id) | Event::TaskStarted(task_id) => {
                let Some(task) = self.tasks.read().await.get(task_id).cloned() else {
                    return;
                };
                if task.state.is_terminal() {
                    agent_lifecycle::SnapshotCommand::RemoveTask(*task_id)
                } else {
                    agent_lifecycle::SnapshotCommand::SaveTask(Box::new(TaskRecord::new(task)))
                }
            }
            // WHY kept: the daemon's stop interrupted these tasks, and the
            // next start reports them as such.
            Event::TaskFailed(_, SystemError::Task(TaskError::Cancelled { .. }))
                if self.stopping =>
            {
                return;
            }
            Event::TaskCompleted(task_id, _) | Event::TaskFailed(task_id, _) => {
                let Some(task) = self.tasks.read().await.get(task_id).cloned() else {
                    return;
                };
                let checks = self
                    .task_checks
                    .read()
                    .await
                    .get(task_id)
                    .cloned()
                    .unwrap_or_default();
                let timing = self.task_timing.read().await.get(task_id).cloned();
                let committed = self
                    .task_committed
                    .read()
                    .await
                    .get(task_id)
                    .cloned()
                    .unwrap_or_default();
                let commit = self.task_commits.read().await.get(task_id).cloned();
                agent_lifecycle::SnapshotCommand::SaveTask(Box::new(
                    TaskRecord::finished(task, checks, timing)
                        .with_committed(committed)
                        .with_commit(commit),
                ))
            }
            _ => return,
        };
        writer.send(command).await;
    }

    /// Save the record of a task the daemon's stop is about to cancel, as it
    /// stands: its state, the checks so far, and the timing so far.
    ///
    /// WHY before the cancel: the record stays unfinished, so the next start
    /// reports the task as interrupted, with what it had done.
    pub(super) async fn record_interrupted(&self, task_id: TaskId) {
        let (Some(writer), true) = (&self.snapshot_writer, self.task_store.is_some()) else {
            return;
        };
        let Some(task) = self.tasks.read().await.get(&task_id).cloned() else {
            return;
        };
        let checks = self
            .task_checks
            .read()
            .await
            .get(&task_id)
            .cloned()
            .unwrap_or_default();
        let mut timing = self.task_timing.read().await.get(&task_id).cloned();
        // WHY folded in: the agent has not ended, so its run is not recorded
        // yet; a resumed attempt keeps what it assumed (I-077).
        if let (Some(tally), Some(attempt)) = (
            self.live_assumptions.read().await.get(&task_id),
            timing.as_mut().and_then(TaskTiming::running),
        ) {
            attempt.assumptions = tally.snapshot();
        }
        writer
            .send(agent_lifecycle::SnapshotCommand::SaveTask(Box::new(
                TaskRecord::interrupted(task, checks, timing),
            )))
            .await;
    }

    /// Append the usage of the task `event` ended to the usage log.
    ///
    /// WHY not when stopping: like its record, a task the daemon's stop
    /// cancelled is reported as interrupted at the next start, and logged
    /// then.
    async fn log_usage(&self, event: &Event) {
        let (Some(writer), true) = (&self.snapshot_writer, self.usage_log.is_some()) else {
            return;
        };
        let task_id = match event {
            Event::TaskFailed(_, SystemError::Task(TaskError::Cancelled { .. }))
                if self.stopping =>
            {
                return;
            }
            Event::TaskCompleted(task_id, _) | Event::TaskFailed(task_id, _) => *task_id,
            _ => return,
        };
        let Some(task) = self.tasks.read().await.get(&task_id).cloned() else {
            return;
        };
        let timing = self.task_timing.read().await.get(&task_id).cloned();
        let mut record =
            crate::execution::UsageRecord::of(&task, timing.as_ref(), chrono::Utc::now());
        // WHY the scheduler's names: spend counts toward the domain its
        // limits know the task by (I-073 S3).
        record.domain = self.scheduler.read().await.named_domains().domain_of(&task);
        writer
            .send(agent_lifecycle::SnapshotCommand::AppendUsage(Box::new(
                record,
            )))
            .await;
    }

    /// Remove `task_id`'s worker checkpoint.
    async fn discard_checkpoint(&self, task_id: TaskId) {
        if let (Some(writer), true) = (&self.snapshot_writer, self.checkpoint_store.is_some()) {
            writer
                .send(agent_lifecycle::SnapshotCommand::RemoveCheckpoint(task_id))
                .await;
        }
    }

    /// Remove the checkpoint of a task that ended, unless a daemon stop or
    /// an unavailable provider cut it short: only those are resumed.
    async fn forget_checkpoint(&self, event: &Event) {
        let task_id = match event {
            Event::TaskFailed(_, SystemError::Task(TaskError::Interrupted)) => return,
            Event::TaskFailed(_, SystemError::LLM(error)) if error.is_provider_unavailable() => {
                return;
            }
            Event::TaskFailed(_, SystemError::Task(TaskError::Cancelled { .. }))
                if self.stopping =>
            {
                return;
            }
            Event::TaskCompleted(task_id, _) | Event::TaskFailed(task_id, _) => *task_id,
            _ => return,
        };
        self.discard_checkpoint(task_id).await;
    }

    /// Put the tasks a previous run recorded back in the registry: a
    /// finished one as it ended, with its checks and timing; an unfinished
    /// one as failed, interrupted, so it can be seen and retried. Nothing
    /// runs either.
    async fn restore_previous(&mut self) {
        for record in std::mem::take(&mut self.previous) {
            let mut task = record.task;
            let task_id = task.id;
            if self.tasks.read().await.contains_key(&task_id) {
                continue;
            }
            if task.state.is_terminal() {
                self.tasks.write().await.insert(task_id, task);
                if !record.checks.is_empty() {
                    self.task_checks
                        .write()
                        .await
                        .insert(task_id, record.checks);
                }
                if let Some(timing) = record.timing {
                    self.task_timing.write().await.insert(task_id, timing);
                }
                if !record.committed.is_empty() {
                    self.task_committed
                        .write()
                        .await
                        .insert(task_id, record.committed);
                }
                if let Some(commit) = record.commit {
                    self.task_commits.write().await.insert(task_id, commit);
                }
                continue;
            }
            let dispatched = !matches!(task.state, TaskState::Pending | TaskState::Queued);
            task.state = TaskState::Failed;
            self.tasks.write().await.insert(task_id, task);
            // WHY kept: the stop saved what the task had done, earlier
            // attempts' checks among it.
            if !record.checks.is_empty() {
                self.task_checks
                    .write()
                    .await
                    .insert(task_id, record.checks);
            }
            let timing = match record.timing {
                Some(timing) => timing.interrupted_at_stop(),
                None => TaskTiming::interrupted(dispatched),
            };
            self.task_timing.write().await.insert(task_id, timing);
            warn!(task = %task_id, dispatched, "a daemon stop interrupted this task; retry it to run it again");
            self.publish_event(
                Event::TaskFailed(task_id, SystemError::Task(TaskError::Interrupted)),
                None,
                None,
            )
            .await;
        }
    }
}

fn scheduler_system_error(error: SchedulerError) -> SystemError {
    SystemError::Internal(format!("scheduler invariant failed: {error}"))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use koteli_shared::id::SnapshotId;
    use koteli_shared::task::{TaskBudget, ToolPermissions};

    use super::*;
    use crate::agent::{AgentBehavior, BehaviorCreationError};
    use crate::execution_plan::ExecutionPlan;
    use crate::message::Mailbox;
    use crate::task_policy::{ExecutionMode, ExecutionShape, ModeDecision};
    use crate::validation::{CheckRun, ValidationResult, ValidationStatus};

    struct WaitingBehavior;

    #[async_trait]
    impl AgentBehavior for WaitingBehavior {
        async fn execute(
            &self,
            mailbox: &mut Mailbox,
            _bus: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            let mut receiver = mailbox.receiver().ok_or_else(|| {
                SystemError::Agent(AgentError::SpawnFailed(
                    "test mailbox receiver unavailable".into(),
                ))
            })?;
            match receiver.recv().await {
                Some(Message::Shutdown) => {
                    Err(AgentError::SpawnFailed("cancelled by test".into()).into())
                }
                _ => Err(AgentError::SpawnFailed("mailbox closed".into()).into()),
            }
        }
    }

    struct WaitingFactory;

    #[async_trait]
    impl BehaviorFactory for WaitingFactory {
        async fn create_behavior(
            &self,
            _task: &Task,
            _agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(Box::new(WaitingBehavior))
        }
    }

    /// Waits like [`WaitingBehavior`], holding the authority a coordinator
    /// plan compiles for its task; says when it starts executing, which the
    /// runtime lets it do only once its authority is registered.
    struct ManagingBehavior(Authority, Arc<tokio::sync::Notify>);

    #[async_trait]
    impl AgentBehavior for ManagingBehavior {
        async fn execute(
            &self,
            mailbox: &mut Mailbox,
            bus: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            self.1.notify_one();
            WaitingBehavior.execute(mailbox, bus).await
        }

        fn authority(&self) -> Option<&Authority> {
            Some(&self.0)
        }
    }

    #[derive(Default)]
    struct ManagingFactory {
        executing: Arc<tokio::sync::Notify>,
        /// The role of the root's agent; every other agent manages.
        role: Option<Role>,
    }

    #[async_trait]
    impl BehaviorFactory for ManagingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            let plan = ExecutionPlan {
                decision: ModeDecision {
                    mode: ExecutionMode::SmallMultiAgent,
                    runs_as: ExecutionShape::Coordinator,
                    reasons: Vec::new(),
                    unresolved: Vec::new(),
                },
                steps: Vec::new(),
            };
            let mut authority = Authority::compile(task, &plan, agent_id);
            if task.parent.is_none()
                && let Some(role) = self.role
            {
                authority.role = role;
            }
            Ok(Box::new(ManagingBehavior(
                authority,
                self.executing.clone(),
            )))
        }
    }

    struct ImmediateBehavior {
        task_id: TaskId,
        agent_id: AgentId,
        reasoning: String,
    }

    #[async_trait]
    impl AgentBehavior for ImmediateBehavior {
        async fn execute(
            &self,
            _mailbox: &mut Mailbox,
            _bus: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            Ok(AgentOutput {
                task_id: self.task_id,
                agent_id: self.agent_id,
                changes: Vec::new(),
                reasoning: self.reasoning.clone(),
                token_usage: 1,
                latency_ms: 1,
                model: "test".into(),
                snapshot_id: SnapshotId::new(),
                change_checks: None,
                reads: Vec::new(),
                bases: Default::default(),
                coordinated: false,
            })
        }
    }

    struct ImmediateFactory;

    #[async_trait]
    impl BehaviorFactory for ImmediateFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(Box::new(ImmediateBehavior {
                task_id: task.id,
                agent_id,
                reasoning: "完了".repeat(150),
            }))
        }
    }

    struct ScriptedWorkflow {
        calls: AtomicUsize,
        task_order: StdMutex<Vec<TaskId>>,
        /// The risk each completed attempt was handed at.
        risks: StdMutex<Vec<koteli_shared::task::RiskLevel>>,
        results: StdMutex<VecDeque<Result<WorkflowResult, SystemError>>>,
        /// The reads each completed attempt was proposed with.
        reads: StdMutex<Vec<Vec<crate::repository::FileRead>>>,
        /// The world version each completed attempt was proposed with.
        world_versions: StdMutex<Vec<Option<u64>>>,
    }

    impl ScriptedWorkflow {
        fn committed() -> Self {
            Self::with_results(Vec::new())
        }

        fn with_results(results: Vec<Result<WorkflowResult, SystemError>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                task_order: StdMutex::new(Vec::new()),
                risks: StdMutex::new(Vec::new()),
                results: StdMutex::new(results.into()),
                reads: StdMutex::new(Vec::new()),
                world_versions: StdMutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl WorkflowDriver for ScriptedWorkflow {
        async fn complete_task(
            &self,
            task: &Task,
            _agent_id: AgentId,
            _based_on_snapshot: SnapshotId,
            proposed: crate::workflow::Proposed,
            _reasoning: String,
            _waits: &WaitClock,
        ) -> Result<WorkflowResult, SystemError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.world_versions
                .lock()
                .unwrap()
                .push(proposed.world_version);
            self.reads.lock().unwrap().push(proposed.reads);
            self.task_order.lock().unwrap().push(task.id);
            self.risks.lock().unwrap().push(task.brief.risk.level);
            self.results.lock().unwrap().pop_front().unwrap_or_else(|| {
                Ok(WorkflowResult::Committed {
                    commit: CommitId::new(),
                    checks: Vec::new(),
                    rebased: Vec::new(),
                })
            })
        }
    }

    struct HangingWorkflow {
        calls: AtomicUsize,
        quiesces: AtomicUsize,
    }

    impl HangingWorkflow {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                quiesces: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl WorkflowDriver for HangingWorkflow {
        async fn complete_task(
            &self,
            _task: &Task,
            _agent_id: AgentId,
            _based_on_snapshot: SnapshotId,
            _proposed: crate::workflow::Proposed,
            _reasoning: String,
            _waits: &WaitClock,
        ) -> Result<WorkflowResult, SystemError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            std::future::pending().await
        }

        async fn quiesce(&self) {
            self.quiesces.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "runtime test".into(),
            kind: "test".into(),
            state: TaskState::Pending,
            priority: 0,
            dependencies: vec![],
            owner: None,
            context_refs: vec![],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: vec![],
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    async fn wait_for_state(runtime: &RuntimeHandle, task_id: TaskId, expected: TaskState) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if runtime
                    .snapshot()
                    .await
                    .unwrap()
                    .task(task_id)
                    .is_some_and(|task| task.state == expected)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    async fn stop_runtime(runtime: &RuntimeHandle, runtime_handle: tokio::task::JoinHandle<()>) {
        runtime.shutdown().await.unwrap();
        runtime_handle.await.unwrap();
    }

    #[tokio::test]
    async fn cancelling_running_task_stops_worker_and_cleans_registries() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler,
            workflow.clone(),
            Arc::new(WaitingFactory),
        );
        let runtime_api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let task = task();
        let task_id = task.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(task).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if matches!(events.recv().await, Ok(Event::TaskStarted(id)) if id == task_id) {
                    break;
                }
            }
        })
        .await
        .unwrap();

        runtime_api.cancel_task(task_id).await.unwrap();
        wait_for_state(&runtime_api, task_id, TaskState::Cancelled).await;
        let snapshot = runtime_api.snapshot().await.unwrap();
        assert!(snapshot.running_agents().is_empty());
        assert_eq!(snapshot.agent_mailbox_count(), 0);
        assert_eq!(workflow.calls.load(Ordering::SeqCst), 0);

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn shutdown_cancels_running_tasks_and_joins_workers() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler.clone(),
            workflow,
            Arc::new(WaitingFactory),
        );
        let runtime_api = runtime.handle();
        let tasks = runtime.tasks.clone();
        let running_agents = runtime.running_agents.clone();
        let mailboxes = runtime.agent_mailboxes.clone();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let task = task();
        let task_id = task.id;
        let runtime_task = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(task).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if matches!(events.recv().await, Ok(Event::TaskStarted(id)) if id == task_id) {
                    break;
                }
            }
        })
        .await
        .unwrap();

        runtime_api.shutdown().await.unwrap();
        runtime_task.await.unwrap();

        assert_eq!(
            tasks.read().await.get(&task_id).map(|task| task.state),
            Some(TaskState::Cancelled)
        );
        assert!(running_agents.read().await.is_empty());
        assert!(mailboxes.read().await.is_empty());
        assert_eq!(scheduler.read().await.running_count(), 0);
    }

    #[tokio::test]
    async fn shutdown_quiesces_workflow_before_aborting_validation() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(HangingWorkflow::new());
        let mut runtime = Runtime::new(
            event_bus,
            scheduler,
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let runtime_task = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(task()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while workflow.calls.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(workflow.quiesces.load(Ordering::SeqCst), 0);

        runtime_api.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), runtime_task)
            .await
            .expect("shutdown must abort a workflow still validating")
            .unwrap();

        assert_eq!(workflow.quiesces.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn zero_duration_budget_fails_task_and_cleans_agent() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler,
            workflow,
            Arc::new(WaitingFactory),
        );
        let runtime_api = runtime.handle();
        let mut limited = task();
        limited.budget.max_duration_secs = 0;
        let task_id = limited.id;
        let runtime_task = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(limited).await.unwrap();
        wait_for_state(&runtime_api, task_id, TaskState::Failed).await;

        let snapshot = runtime_api.snapshot().await.unwrap();
        assert!(snapshot.running_agents().is_empty());
        assert_eq!(snapshot.agent_mailbox_count(), 0);
        assert!(
            event_bus
                .events_for_task(task_id)
                .await
                .iter()
                .any(|record| {
                    matches!(
                        record.event,
                        Event::TaskFailed(_, SystemError::Task(TaskError::Timeout(_)))
                    )
                })
        );

        stop_runtime(&runtime_api, runtime_task).await;
    }

    #[tokio::test]
    async fn deadline_applies_across_agent_and_workflow_execution() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(HangingWorkflow::new());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler,
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let mut limited = task();
        limited.deadline = Some(Utc::now() + chrono::Duration::milliseconds(200));
        let task_id = limited.id;
        let runtime_task = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(limited).await.unwrap();
        wait_for_state(&runtime_api, task_id, TaskState::Failed).await;

        assert_eq!(workflow.calls.load(Ordering::SeqCst), 1);
        assert!(
            event_bus
                .events_for_task(task_id)
                .await
                .iter()
                .any(|record| {
                    matches!(
                        record.event,
                        Event::TaskFailed(_, SystemError::Task(TaskError::Timeout(_)))
                    )
                })
        );

        stop_runtime(&runtime_api, runtime_task).await;
    }

    #[tokio::test]
    async fn completion_is_applied_once_even_when_observation_receiver_lags() {
        let event_bus = Arc::new(EventBus::new());
        let _lagging_receiver = event_bus.subscribe(crate::event::EventFilter::All);
        for _ in 0..300 {
            event_bus
                .publish(Event::Tick, None, None, None)
                .await
                .unwrap();
        }

        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler,
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let task = task();
        let task_id = task.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(task).await.unwrap();
        wait_for_state(&runtime_api, task_id, TaskState::Merged).await;

        assert_eq!(workflow.calls.load(Ordering::SeqCst), 1);
        let completion_events = event_bus
            .events_for_task(task_id)
            .await
            .into_iter()
            .filter(|record| matches!(record.event, Event::TaskCompleted(_, _)))
            .count();
        assert_eq!(completion_events, 1);

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn retry_exhaustion_reaches_terminal_state_and_emits_one_failure() {
        let validation_failure = || {
            Ok(WorkflowResult::ValidationFailed {
                results: vec![ValidationResult {
                    check_name: "test".into(),
                    status: ValidationStatus::Failed,
                    is_hard: false,
                    message: Some("still broken".into()),
                    run: None,
                }],
                is_fatal: false,
                raised_risk: None,
            })
        };
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![
            validation_failure(),
            validation_failure(),
        ]));
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler,
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let mut retrying_task = task();
        retrying_task.budget.max_retries = 1;
        let task_id = retrying_task.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(retrying_task).await.unwrap();
        wait_for_state(&runtime_api, task_id, TaskState::RetryExhausted).await;

        assert_eq!(workflow.calls.load(Ordering::SeqCst), 2);
        let failures = event_bus
            .events_for_task(task_id)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                Event::TaskFailed(_, error) => Some(error),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(failures.len(), 1);
        assert!(matches!(
            &failures[0],
            SystemError::Task(TaskError::RetryExhausted { attempts: 2, .. })
        ));

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    fn writing_task(target: &str) -> Task {
        use koteli_shared::task::{ContextKind, ContextRef, Scope};
        Task {
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: target.into(),
                scope: Scope::ReadWrite,
            }],
            ..task()
        }
    }

    #[tokio::test]
    async fn an_overlapping_task_waits_for_the_writer_and_is_announced_once() {
        let event_bus = Arc::new(EventBus::new());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(2))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(WaitingFactory),
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let writer = writing_task("src/lib.rs");
        let waiting = writing_task("src/lib.rs");
        let (writer_id, waiting_id) = (writer.id, waiting.id);

        api.submit_task(writer).await.unwrap();
        wait_for_state(&api, writer_id, TaskState::Running).await;
        api.submit_task(waiting).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let snapshot = api.snapshot().await.unwrap();
        assert_eq!(snapshot.task(waiting_id).unwrap().state, TaskState::Queued);
        assert_eq!(snapshot.running_count(), 1);

        api.cancel_task(writer_id).await.unwrap();
        wait_for_state(&api, waiting_id, TaskState::Running).await;
        let blocked: Vec<_> = event_bus
            .events_for_task(waiting_id)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                Event::TaskBlocked(_, by) => Some(by),
                _ => None,
            })
            .collect();
        assert_eq!(blocked, vec![vec![writer_id]]);

        api.cancel_task(waiting_id).await.unwrap();
        stop_runtime(&api, handle).await;
    }

    /// Commits after marking a human wait longer than the task's whole time.
    struct HumanGateWorkflow(Duration);

    #[async_trait]
    impl WorkflowDriver for HumanGateWorkflow {
        async fn complete_task(
            &self,
            _task: &Task,
            _agent_id: AgentId,
            _based_on_snapshot: SnapshotId,
            _proposed: crate::workflow::Proposed,
            _reasoning: String,
            waits: &WaitClock,
        ) -> Result<WorkflowResult, SystemError> {
            let _waiting = waits.waiting();
            tokio::time::sleep(self.0).await;
            Ok(WorkflowResult::Committed {
                commit: CommitId::new(),
                checks: Vec::new(),
                rebased: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn a_human_answering_the_gate_is_not_charged_to_the_deadline() {
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(HumanGateWorkflow(Duration::from_millis(1500))),
            Arc::new(ImmediateFactory),
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let mut gated = task();
        gated.budget.max_duration_secs = 1;
        let task_id = gated.id;

        api.submit_task(gated).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let state = api.snapshot().await.unwrap().task(task_id).unwrap().state;
                if state.is_terminal() {
                    break state;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .map(|state| assert_eq!(state, TaskState::Merged))
        .unwrap();
        stop_runtime(&api, handle).await;
    }

    /// Writes `src/a.rs` as `new` for every task.
    struct WritesAFile;

    #[async_trait]
    impl BehaviorFactory for WritesAFile {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(Box::new(WritingBehavior(output(
                task.id,
                agent_id,
                vec![koteli_shared::event::FileChange {
                    path: "src/a.rs".into(),
                    old_hash: Some(crate::repository::content_hash(b"old")),
                    new_content: b"new".to_vec(),
                    change_type: koteli_shared::event::ChangeType::Modify,
                }],
            ))))
        }
    }

    #[tokio::test]
    async fn a_merged_task_keeps_its_committed_files_across_a_restart() {
        let store = Arc::new(RecordingTaskStore::default());
        let (_, mut runtime) = recorded_runtime(Arc::new(WritesAFile), &store);
        let api = runtime.handle();
        let task = task();
        let task_id = task.id;
        let handle = tokio::spawn(async move { runtime.run().await });
        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        let committed = vec![CommittedFile {
            path: "src/a.rs".into(),
            hash: Some(crate::repository::content_hash(b"new")),
        }];
        assert_eq!(
            api.snapshot().await.unwrap().committed(task_id),
            &committed[..]
        );
        stop_runtime(&api, handle).await;

        let record = store.records.lock().unwrap()[&task_id].clone();
        assert_eq!(
            record.committed, committed,
            "the finished record keeps them"
        );
        assert!(
            record
                .commit
                .as_deref()
                .is_some_and(|commit| !commit.is_empty()),
            "and the id of the commit that merged it: {:?}",
            record.commit
        );

        let restarted = Arc::new(RecordingTaskStore::default());
        let (_, runtime) = recorded_runtime(Arc::new(ImmediateFactory), &restarted);
        let mut runtime = runtime.with_previous_tasks(vec![record]);
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;
        assert_eq!(
            snapshot.committed(task_id),
            &committed[..],
            "a restart restores them"
        );
    }

    #[tokio::test]
    async fn a_merged_change_records_the_files_as_the_workflow_committed_them() {
        let merged = koteli_shared::event::FileChange {
            path: "src/a.rs".into(),
            old_hash: Some(crate::repository::content_hash(b"theirs")),
            new_content: b"merged".to_vec(),
            change_type: koteli_shared::event::ChangeType::Modify,
        };
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::with_results(vec![Ok(
                WorkflowResult::Committed {
                    commit: CommitId::new(),
                    checks: Vec::new(),
                    rebased: vec![merged],
                },
            )])),
            Arc::new(WritesAFile),
        );
        let api = runtime.handle();
        let task = task();
        let task_id = task.id;
        let handle = tokio::spawn(async move { runtime.run().await });
        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;

        assert_eq!(
            api.snapshot().await.unwrap().committed(task_id),
            &[CommittedFile {
                path: "src/a.rs".into(),
                hash: Some(crate::repository::content_hash(b"merged")),
            }][..],
            "the merged bytes, not the agent's, are what the project holds"
        );
        stop_runtime(&api, handle).await;
    }

    #[tokio::test]
    async fn a_committed_task_records_its_queue_wait_agent_run_and_workflow() {
        let typecheck = ValidationResult::passed("TypeCheck", true).with_run(CheckRun {
            duration_ms: 63_000,
            timed_out: false,
            model_tokens: None,
            model_call: None,
        });
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![Ok(
            WorkflowResult::Committed {
                commit: CommitId::new(),
                checks: vec![typecheck.clone()],
                rebased: Vec::new(),
            },
        )]));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow,
            Arc::new(ImmediateFactory),
        );
        let api = runtime.handle();
        let task = task();
        let task_id = task.id;
        let handle = tokio::spawn(async move { runtime.run().await });
        assert!(api.snapshot().await.unwrap().timing(task_id).is_none());

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;

        let snapshot = api.snapshot().await.unwrap();
        let timing = snapshot.timing(task_id).unwrap();
        assert!(timing.queued.is_some());
        assert_eq!(timing.attempts.len(), 1);
        let attempt = &timing.attempts[0];
        assert_eq!(attempt.outcome, AttemptOutcome::Committed);
        assert!(attempt.agent.is_some());
        assert!(attempt.workflow.is_some());
        assert_eq!(attempt.human_wait, Duration::ZERO);
        assert_eq!(attempt.checks, vec![typecheck]);
        stop_runtime(&api, handle).await;
    }

    #[tokio::test]
    async fn a_wait_cycle_fails_its_youngest_task_with_the_cycle_named() {
        let scheduler = Arc::new(RwLock::new(Scheduler::new(0)));
        let event_bus = Arc::new(EventBus::new());
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let mut runtime = Runtime::new(
            event_bus,
            scheduler.clone(),
            Arc::new(ScriptedWorkflow::with_results(Vec::new())),
            Arc::new(ImmediateFactory),
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let (older, younger) = (task(), task());
        let (older_id, younger_id) = (older.id, younger.id);
        api.submit_task(older).await.unwrap();
        api.submit_task(younger).await.unwrap();
        {
            let mut scheduler = scheduler.write().await;
            scheduler.inject_wait(older_id, younger_id);
            scheduler.inject_wait(younger_id, older_id);
        }

        // WHY a third task: submitting one runs a scheduling pass.
        api.submit_task(task()).await.unwrap();
        wait_for_state(&api, younger_id, TaskState::Cancelled).await;
        let reason = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::TaskFailed(id, SystemError::Internal(reason))) =
                    events.recv().await
                    && id == younger_id
                {
                    return reason;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            reason,
            format!("deadlock: {older_id} waits on {younger_id} waits on {older_id}"),
        );

        let snapshot = api.snapshot().await.unwrap();
        assert_eq!(
            snapshot.task(older_id).unwrap().state,
            TaskState::Queued,
            "the older one waits on"
        );
        stop_runtime(&api, handle).await;
    }

    struct FixedClock(u64);

    impl crate::world::WorldClock for FixedClock {
        fn version(&self) -> u64 {
            self.0
        }
    }

    #[tokio::test]
    async fn an_attempt_records_the_world_version_it_started_at_and_proposes_with_it() {
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![Ok(
            WorkflowResult::Committed {
                commit: CommitId::new(),
                checks: Vec::new(),
                rebased: Vec::new(),
            },
        )]));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow.clone(),
            Arc::new(ImmediateFactory),
        )
        .with_world_clock(Arc::new(FixedClock(7)));
        let api = runtime.handle();
        let task = task();
        let task_id = task.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;

        let snapshot = api.snapshot().await.unwrap();
        assert_eq!(
            snapshot.timing(task_id).unwrap().attempts[0].world_version,
            Some(7)
        );
        assert_eq!(*workflow.world_versions.lock().unwrap(), [Some(7)]);
        stop_runtime(&api, handle).await;
    }

    /// A clock the factory moves while it creates the behavior, as its
    /// observation of an edit made outside koteli does.
    struct ObservingFactory(Arc<std::sync::atomic::AtomicU64>);

    struct SharedClock(Arc<std::sync::atomic::AtomicU64>);

    impl crate::world::WorldClock for SharedClock {
        fn version(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl BehaviorFactory for ObservingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            ImmediateFactory.create_behavior(task, agent_id).await
        }
    }

    /// F17: an outside edit observed as the attempt starts made a new world
    /// version, which the worker read; the attempt names that one and
    /// proposes with it, not the version before it.
    #[tokio::test]
    async fn an_attempt_names_the_world_version_its_behavior_observed() {
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![Ok(
            WorkflowResult::Committed {
                commit: CommitId::new(),
                checks: Vec::new(),
                rebased: Vec::new(),
            },
        )]));
        let version = Arc::new(std::sync::atomic::AtomicU64::new(1));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow.clone(),
            Arc::new(ObservingFactory(version.clone())),
        )
        .with_world_clock(Arc::new(SharedClock(version)));
        let api = runtime.handle();
        let task = task();
        let task_id = task.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;

        let snapshot = api.snapshot().await.unwrap();
        assert_eq!(
            snapshot.timing(task_id).unwrap().attempts[0].world_version,
            Some(2)
        );
        assert_eq!(*workflow.world_versions.lock().unwrap(), [Some(2)]);
        stop_runtime(&api, handle).await;
    }

    #[tokio::test]
    async fn a_retried_attempt_keeps_its_timed_out_check_and_the_next_one_commits() {
        let timed_out =
            ValidationResult::failed("Tests", false, "process timed out").with_run(CheckRun {
                duration_ms: 120_000,
                timed_out: true,
                model_tokens: None,
                model_call: None,
            });
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![Ok(
            WorkflowResult::ValidationFailed {
                results: vec![timed_out.clone()],
                is_fatal: false,
                raised_risk: None,
            },
        )]));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow,
            Arc::new(ImmediateFactory),
        );
        let api = runtime.handle();
        let mut retried = task();
        retried.budget.max_retries = 1;
        let task_id = retried.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(retried).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;

        let snapshot = api.snapshot().await.unwrap();
        let attempts = &snapshot.timing(task_id).unwrap().attempts;
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0].outcome, AttemptOutcome::Retried);
        assert_eq!(attempts[0].checks, vec![timed_out]);
        assert!(attempts[0].checks[0].timed_out());
        assert_eq!(attempts[1].outcome, AttemptOutcome::Committed);
        stop_runtime(&api, handle).await;
    }

    /// Runs `task` with up to three retries against a workflow that rejects
    /// it with `rejections` in turn, then commits; the attempts it made.
    async fn attempts_after(
        rejections: Vec<Vec<ValidationResult>>,
    ) -> (TaskState, Vec<AttemptTiming>) {
        let workflow = Arc::new(ScriptedWorkflow::with_results(
            rejections
                .into_iter()
                .map(|results| {
                    Ok(WorkflowResult::ValidationFailed {
                        results,
                        is_fatal: false,
                        raised_risk: None,
                    })
                })
                .collect(),
        ));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow,
            Arc::new(ImmediateFactory),
        );
        let api = runtime.handle();
        let mut retried = task();
        retried.budget.max_retries = 3;
        let task_id = retried.id;
        let handle = tokio::spawn(async move { runtime.run().await });
        api.submit_task(retried).await.unwrap();
        let state = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let state = api.snapshot().await.unwrap().tasks()[&task_id].state;
                if state.is_terminal() {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the task ended");
        let attempts = api
            .snapshot()
            .await
            .unwrap()
            .timing(task_id)
            .unwrap()
            .attempts
            .clone();
        stop_runtime(&api, handle).await;
        (state, attempts)
    }

    #[tokio::test]
    async fn a_repeated_failure_stops_the_retries_before_the_budget_runs_out() {
        let same = || {
            vec![ValidationResult::failed(
                "TypeCheck",
                true,
                "error[E0308]: mismatched types",
            )]
        };
        let (state, attempts) = attempts_after(vec![same(), same(), same(), same()]).await;
        assert_eq!(state, TaskState::RetryExhausted);
        assert_eq!(
            attempts
                .iter()
                .map(|attempt| attempt.outcome)
                .collect::<Vec<_>>(),
            [
                AttemptOutcome::Retried,
                AttemptOutcome::Failed(FailureKind::Checks)
            ],
            "two attempts, not four"
        );
        assert_eq!(crate::re_evaluation::no_progress(&attempts), Some((1, 2)));
    }

    #[tokio::test]
    async fn a_changing_failure_keeps_retrying() {
        let failing = |message: &str| vec![ValidationResult::failed("TypeCheck", true, message)];
        let (state, attempts) =
            attempts_after(vec![failing("error[E0308]"), failing("error[E0425]")]).await;
        assert_eq!(state, TaskState::Merged);
        assert_eq!(attempts.len(), 3);
    }

    /// Spends one model call through its mailbox, then completes, or fails
    /// with `fail`.
    struct SpendingFactory {
        fail: Option<SystemError>,
    }

    #[async_trait]
    impl BehaviorFactory for SpendingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            struct Spending(TaskId, AgentId, Option<SystemError>);
            #[async_trait]
            impl AgentBehavior for Spending {
                async fn execute(
                    &self,
                    mailbox: &mut Mailbox,
                    _bus: &EventBus,
                ) -> Result<AgentOutput, SystemError> {
                    let usage = koteli_shared::context::LlmUsage {
                        status: koteli_shared::context::LlmUsageStatus::Exact,
                        input_tokens: Some(1_800),
                        output_tokens: Some(40),
                        cached_input_tokens: Some(1_000),
                        ..Default::default()
                    };
                    mailbox.usage().add_call("test-model", &usage, 2);
                    mailbox.usage().add_gateway(300, None);
                    if let Some(error) = &self.2 {
                        return Err(error.clone());
                    }
                    Ok(AgentOutput {
                        task_id: self.0,
                        agent_id: self.1,
                        changes: Vec::new(),
                        reasoning: String::new(),
                        token_usage: 1_840,
                        latency_ms: 1,
                        model: "test-model".into(),
                        snapshot_id: SnapshotId::new(),
                        change_checks: None,
                        reads: Vec::new(),
                        bases: Default::default(),
                        coordinated: false,
                    })
                }
            }
            Ok(Box::new(Spending(task.id, agent_id, self.fail.clone())))
        }
    }

    #[tokio::test]
    async fn each_attempt_keeps_what_it_spent_its_review_included() {
        let review = ValidationResult::failed("Review", false, "criterion not met").with_run(
            CheckRun::new(Duration::from_secs(3), false)
                .with_model_tokens(700)
                .with_model_call(Some(crate::usage::ModelCall {
                    model: "review-model".into(),
                    input_tokens: 650,
                    output_tokens: 50,
                    ..Default::default()
                })),
        );
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![Ok(
            WorkflowResult::ValidationFailed {
                results: vec![review],
                is_fatal: false,
                raised_risk: None,
            },
        )]));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow,
            Arc::new(SpendingFactory { fail: None }),
        );
        let api = runtime.handle();
        let mut retried = task();
        retried.budget.max_retries = 1;
        let task_id = retried.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(retried).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let attempts = &snapshot.timing(task_id).unwrap().attempts;
        let first = attempts[0]
            .usage
            .as_ref()
            .expect("the first attempt's usage");
        assert_eq!(first.model.as_deref(), Some("test-model"));
        assert_eq!(
            (first.model_calls, first.tool_calls, first.input_tokens),
            (1, 2, 1_800)
        );
        assert_eq!(first.cached_input_tokens, 1_000);
        assert_eq!(first.first_call_input_tokens, Some(1_800));
        assert_eq!((first.gateway_tokens, first.review_tokens), (300, 700));
        assert_eq!(
            first.review_call.as_ref().map(|call| call.model.as_str()),
            Some("review-model")
        );
        let second = attempts[1]
            .usage
            .as_ref()
            .expect("the second attempt's usage");
        assert_eq!((second.model_calls, second.review_tokens), (1, 0));
    }

    /// Asks its delegating human one question (recorded, unanswered), then
    /// fails.
    struct AsksThenFailsFactory;

    #[async_trait]
    impl BehaviorFactory for AsksThenFailsFactory {
        async fn create_behavior(
            &self,
            _task: &Task,
            _agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            struct AsksThenFails;
            #[async_trait]
            impl AgentBehavior for AsksThenFails {
                async fn execute(
                    &self,
                    mailbox: &mut Mailbox,
                    _bus: &EventBus,
                ) -> Result<AgentOutput, SystemError> {
                    mailbox
                        .questions()
                        .add(crate::human_question::AskedQuestion::new(
                            "seconds or milliseconds?".into(),
                            &crate::human_question::HumanReply::Unanswered,
                            Duration::from_millis(5),
                        ));
                    Err(AgentError::SpawnFailed("failed after asking".into()).into())
                }
            }
            Ok(Box::new(AsksThenFails))
        }
    }

    #[tokio::test]
    async fn a_failed_attempt_keeps_the_questions_its_worker_asked() {
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(AsksThenFailsFactory),
        );
        let api = runtime.handle();
        let asking = task();
        let task_id = asking.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(asking).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Failed).await;
        let snapshot = api.snapshot().await.unwrap();
        let attempts = &snapshot.timing(task_id).expect("timed").attempts;

        assert!(matches!(attempts[0].outcome, AttemptOutcome::Failed(_)));
        let asked: Vec<&str> = attempts[0]
            .questions
            .iter()
            .map(|question| question.question.as_str())
            .collect();
        assert_eq!(asked, ["seconds or milliseconds?"]);

        api.shutdown().await.unwrap();
        handle.await.unwrap();
    }

    /// Spends one model call, then waits until the test releases it.
    struct WaitingSpendFactory {
        release: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl BehaviorFactory for WaitingSpendFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            struct WaitingSpend(TaskId, AgentId, Arc<tokio::sync::Notify>);
            #[async_trait]
            impl AgentBehavior for WaitingSpend {
                async fn execute(
                    &self,
                    mailbox: &mut Mailbox,
                    _bus: &EventBus,
                ) -> Result<AgentOutput, SystemError> {
                    let usage = koteli_shared::context::LlmUsage {
                        status: koteli_shared::context::LlmUsageStatus::Exact,
                        input_tokens: Some(100),
                        output_tokens: Some(10),
                        ..Default::default()
                    };
                    mailbox.usage().add_call("test-model", &usage, 0);
                    self.2.notified().await;
                    Ok(AgentOutput {
                        task_id: self.0,
                        agent_id: self.1,
                        changes: Vec::new(),
                        reasoning: String::new(),
                        token_usage: 110,
                        latency_ms: 1,
                        model: "test-model".into(),
                        snapshot_id: SnapshotId::new(),
                        change_checks: None,
                        reads: Vec::new(),
                        bases: Default::default(),
                        coordinated: false,
                    })
                }
            }
            Ok(Box::new(WaitingSpend(
                task.id,
                agent_id,
                self.release.clone(),
            )))
        }
    }

    #[tokio::test]
    async fn a_running_attempts_spend_shows_before_it_ends_and_once_after() {
        let release = Arc::new(tokio::sync::Notify::new());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(WaitingSpendFactory {
                release: release.clone(),
            }),
        );
        let api = runtime.handle();
        let waiting = task();
        let task_id = waiting.id;
        let handle = tokio::spawn(async move { runtime.run().await });
        let input_spent = |snapshot: &RuntimeSnapshot| {
            snapshot
                .spent_under(task_id)
                .iter()
                .map(|usage| usage.input_tokens)
                .collect::<Vec<_>>()
        };

        api.submit_task(waiting).await.unwrap();
        let running = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let snapshot = api.snapshot().await.unwrap();
                if !snapshot.spent_under(task_id).is_empty() {
                    return snapshot;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the running attempt's spend shows in the snapshot");
        assert_eq!(input_spent(&running), [100]);

        release.notify_one();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        let ended = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;
        assert_eq!(input_spent(&ended), [100]);
    }

    #[tokio::test]
    async fn a_failed_attempt_keeps_what_it_spent() {
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(SpendingFactory {
                fail: Some(SystemError::Agent(AgentError::SpawnFailed(
                    "backend think error".into(),
                ))),
            }),
        );
        let api = runtime.handle();
        let failing = task();
        let task_id = failing.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(failing).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Failed).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let attempt = &snapshot.timing(task_id).unwrap().attempts[0];
        assert_eq!(attempt.outcome, AttemptOutcome::Failed(FailureKind::Agent));
        let usage = attempt.usage.as_ref().expect("the failed attempt's usage");
        assert_eq!((usage.model_calls, usage.input_tokens), (1, 1_800));
    }

    #[tokio::test]
    async fn the_snapshot_serves_the_checks_of_a_tasks_latest_validated_attempt() {
        let check = |name: &str, status| ValidationResult {
            check_name: name.into(),
            status,
            is_hard: true,
            message: (status != ValidationStatus::Passed).then(|| format!("{name} said so")),
            run: None,
        };
        let passing = vec![
            check("TypeCheck", ValidationStatus::Passed),
            check("Tests", ValidationStatus::Skipped),
        ];
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![
            Ok(WorkflowResult::ValidationFailed {
                results: vec![check("TypeCheck", ValidationStatus::Failed)],
                is_fatal: false,
                raised_risk: None,
            }),
            Ok(WorkflowResult::Committed {
                commit: CommitId::new(),
                checks: passing.clone(),
                rebased: Vec::new(),
            }),
        ]));
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            scheduler,
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let mut retrying_task = task();
        retrying_task.budget.max_retries = 1;
        let task_id = retrying_task.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(retrying_task).await.unwrap();
        wait_for_state(&runtime_api, task_id, TaskState::Merged).await;

        let snapshot = runtime_api.snapshot().await.unwrap();
        assert_eq!(
            snapshot.checks(task_id),
            passing.as_slice(),
            "the passing retry replaces the failed attempt's checks"
        );
        assert!(snapshot.checks(TaskId::new()).is_empty());

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn a_risk_a_rejected_change_raised_carries_into_the_retry_and_never_drops() {
        use koteli_shared::task::{RiskAssessment, RiskFactor, RiskLevel};

        // WHY a message per attempt: two identical rejections would stop
        // the retries as no progress (I-034), and this test is about risk.
        let failed = |raised_risk: Option<RiskAssessment>, message: &str| {
            Ok(WorkflowResult::ValidationFailed {
                results: vec![ValidationResult {
                    check_name: "Review".into(),
                    status: ValidationStatus::Failed,
                    is_hard: false,
                    message: Some(message.into()),
                    run: None,
                }],
                is_fatal: false,
                raised_risk,
            })
        };
        let high = RiskAssessment::from_factors(vec![RiskFactor::SecuritySensitive(
            "src/auth/session.rs".into(),
        )]);
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![
            failed(Some(high.clone()), "unmet: criterion 1"),
            // A lower re-assessment later never lowers the stored risk.
            failed(Some(RiskAssessment::default()), "unmet: criterion 2"),
        ]));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let api = runtime.handle();
        let mut retrying = task();
        retrying.budget.max_retries = 2;
        let task_id = retrying.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(retrying).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        assert_eq!(
            *workflow.risks.lock().unwrap(),
            [RiskLevel::Low, RiskLevel::High, RiskLevel::High],
            "the attempts after the raising one run at the raised risk"
        );
        assert_eq!(snapshot.task(task_id).unwrap().brief.risk, high);
    }

    #[tokio::test]
    async fn dependent_task_is_released_only_after_dependency_merges() {
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(2)));
        let mut runtime = Runtime::new(
            event_bus,
            scheduler,
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let dependency = task();
        let dependency_id = dependency.id;
        let mut dependent = task();
        dependent.dependencies.push(dependency_id);
        let dependent_id = dependent.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(dependency).await.unwrap();
        runtime_api.submit_task(dependent).await.unwrap();

        wait_for_state(&runtime_api, dependency_id, TaskState::Merged).await;
        wait_for_state(&runtime_api, dependent_id, TaskState::Merged).await;
        assert_eq!(
            *workflow.task_order.lock().unwrap(),
            vec![dependency_id, dependent_id]
        );

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn missing_dependency_submission_is_rejected_without_registration() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler.clone(),
            workflow,
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let mut invalid = task();
        let missing = TaskId::new();
        invalid.dependencies.push(missing);
        let task_id = invalid.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        assert_eq!(
            runtime_api.submit_task(invalid).await,
            Err(RuntimeError::Scheduler(SchedulerError::MissingDependency {
                task_id,
                dependency: missing,
            }))
        );
        assert!(
            !runtime_api
                .snapshot()
                .await
                .unwrap()
                .tasks()
                .contains_key(&task_id)
        );
        assert!(!scheduler.read().await.dag().contains_node(task_id));

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn child_submission_validates_owner_dependencies_and_running_parent() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(event_bus, scheduler, workflow, Arc::new(ImmediateFactory));
        let runtime_api = runtime.handle();
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let parent_agent = AgentId::new();

        let wrong_owner = task();
        let wrong_owner_id = wrong_owner.id;
        assert_eq!(
            runtime_api
                .submit_child_task(parent_agent, wrong_owner)
                .await,
            Err(RuntimeError::InvalidChildOwner {
                task_id: wrong_owner_id,
                expected: parent_agent,
                actual: None,
            })
        );

        let mut dependent_child = task();
        dependent_child.owner = Some(parent_agent);
        dependent_child.dependencies.push(TaskId::new());
        let dependent_child_id = dependent_child.id;
        assert_eq!(
            runtime_api
                .submit_child_task(parent_agent, dependent_child)
                .await,
            Err(RuntimeError::ChildTaskHasDependencies(dependent_child_id))
        );

        let mut orphan_child = task();
        orphan_child.owner = Some(parent_agent);
        let orphan_child_id = orphan_child.id;
        assert_eq!(
            runtime_api
                .submit_child_task(parent_agent, orphan_child)
                .await,
            Err(RuntimeError::AgentNotFound(parent_agent))
        );

        let snapshot = runtime_api.snapshot().await.unwrap();
        for task_id in [wrong_owner_id, dependent_child_id, orphan_child_id] {
            assert!(!snapshot.tasks().contains_key(&task_id));
        }

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    /// An ordered step waits for an earlier step of its own split task, and
    /// for nothing else (I-051 S4b).
    #[tokio::test]
    async fn a_child_may_depend_on_its_siblings_and_only_on_them() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(4)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let factory = Arc::new(ManagingFactory::default());
        let executing = factory.executing.clone();
        let mut runtime = Runtime::new(event_bus, scheduler, workflow, factory);
        let runtime_api = runtime.handle();
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let parent_agent = running_parent(&runtime_api, task(), Some(&executing)).await;
        let unrelated = task();
        let unrelated_id = unrelated.id;
        runtime_api.submit_task(unrelated).await.unwrap();

        let mut first = task();
        first.owner = Some(parent_agent);
        let first_id = first.id;
        runtime_api
            .submit_child_task(parent_agent, first)
            .await
            .unwrap();
        let mut second = task();
        second.owner = Some(parent_agent);
        second.dependencies = vec![first_id];
        let second_id = second.id;
        let mut stray = task();
        stray.owner = Some(parent_agent);
        stray.dependencies = vec![unrelated_id];
        let stray_id = stray.id;

        assert_eq!(
            runtime_api.submit_child_task(parent_agent, second).await,
            Ok(second_id)
        );
        assert_eq!(
            runtime_api.submit_child_task(parent_agent, stray).await,
            Err(RuntimeError::ChildTaskHasDependencies(stray_id))
        );
        let snapshot = runtime_api.snapshot().await.unwrap();
        assert_eq!(snapshot.tasks()[&second_id].dependencies, vec![first_id]);
        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn a_child_task_records_its_parent_and_inherits_its_session() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(2)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let factory = Arc::new(ManagingFactory::default());
        let executing = factory.executing.clone();
        let mut runtime = Runtime::new(event_bus, scheduler, workflow, factory);
        let runtime_api = runtime.handle();
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        let mut parent = task();
        parent.session = Some("conversation-1".into());
        let parent_id = parent.id;
        let parent_agent = running_parent(&runtime_api, parent, Some(&executing)).await;

        let mut child = task();
        child.owner = Some(parent_agent);
        // An agent's own claim is overridden by the runtime.
        child.session = Some("somewhere-else".into());
        let child_id = child.id;
        runtime_api
            .submit_child_task(parent_agent, child)
            .await
            .unwrap();

        let snapshot = runtime_api.snapshot().await.unwrap();
        let child = &snapshot.tasks()[&child_id];
        assert_eq!(child.parent, Some(parent_id));
        assert_eq!(child.session.as_deref(), Some("conversation-1"));

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    /// The lifecycle moves the runtime published for `agent`, in order.
    async fn lifecycle_moves(
        event_bus: &EventBus,
        task_id: TaskId,
        agent: Option<AgentId>,
    ) -> Vec<(LifecycleState, LifecycleState)> {
        event_bus
            .events_for_task(task_id)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                Event::AgentLifecycleChanged { id, from, to, .. }
                    if agent.is_none_or(|agent| agent == id) =>
                {
                    Some((from, to))
                }
                _ => None,
            })
            .collect()
    }

    /// Keeps snapshots in memory and records every write it was asked for.
    #[derive(Default)]
    struct RecordingStore {
        snapshots: StdMutex<HashMap<AgentId, crate::execution::ExecutionSnapshot>>,
        writes: AtomicUsize,
    }

    #[async_trait]
    impl crate::execution::ExecutionStore for RecordingStore {
        async fn save(
            &self,
            snapshot: &crate::execution::ExecutionSnapshot,
        ) -> Result<(), crate::execution::ExecutionStoreError> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            self.snapshots
                .lock()
                .unwrap()
                .insert(snapshot.agent_id, snapshot.clone());
            Ok(())
        }

        async fn load(
            &self,
            agent_id: AgentId,
        ) -> Result<
            Option<crate::execution::ExecutionSnapshot>,
            crate::execution::ExecutionStoreError,
        > {
            Ok(self.snapshots.lock().unwrap().get(&agent_id).cloned())
        }

        async fn list(
            &self,
        ) -> Result<crate::execution::StoredSnapshots, crate::execution::ExecutionStoreError>
        {
            Ok(crate::execution::StoredSnapshots {
                snapshots: self.snapshots.lock().unwrap().values().cloned().collect(),
                unreadable: Vec::new(),
            })
        }

        async fn remove(
            &self,
            agent_id: AgentId,
        ) -> Result<(), crate::execution::ExecutionStoreError> {
            self.snapshots.lock().unwrap().remove(&agent_id);
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_committed_agent_publishes_each_move_and_leaves_no_snapshot() {
        let event_bus = Arc::new(EventBus::new());
        let store = Arc::new(RecordingStore::default());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(ImmediateFactory),
        )
        .with_execution_store(store.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;

        use LifecycleState::*;
        assert_eq!(
            lifecycle_moves(&event_bus, task_id, None).await,
            vec![(Created, Ready), (Ready, Running), (Running, Completed)]
        );
        assert!(store.snapshots.lock().unwrap().is_empty());
        assert_eq!(store.writes.load(Ordering::SeqCst), 2, "ready and running");
    }

    #[tokio::test]
    async fn a_daemon_stop_leaves_the_running_agent_s_snapshot_for_the_next_start() {
        let store = Arc::new(RecordingStore::default());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(WaitingFactory),
        )
        .with_execution_store(store.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Running).await;
        tokio::time::timeout(Duration::from_secs(2), async {
            while store.snapshots.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        stop_runtime(&api, handle).await;

        let left: Vec<TaskId> = store
            .snapshots
            .lock()
            .unwrap()
            .values()
            .map(|snapshot| snapshot.task_id)
            .collect();
        assert_eq!(
            left,
            [task_id],
            "ADR-0017: the snapshot a stop leaves names what the next start resumes"
        );
    }

    #[tokio::test]
    async fn a_running_agent_keeps_a_snapshot_until_it_is_cancelled() {
        let event_bus = Arc::new(EventBus::new());
        let store = Arc::new(RecordingStore::default());
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(WaitingFactory),
        )
        .with_execution_store(store.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Running).await;
        tokio::time::timeout(Duration::from_secs(2), async {
            while store.snapshots.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let saved: Vec<_> = store.snapshots.lock().unwrap().values().cloned().collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].task_id, task_id);
        assert_eq!(saved[0].lifecycle_state, LifecycleState::Running);
        assert_eq!(saved[0].revision, 1, "ready was revision 0");

        api.cancel_task(task_id).await.unwrap();
        stop_runtime(&api, handle).await;
        assert!(store.snapshots.lock().unwrap().is_empty());
        assert_eq!(
            lifecycle_moves(&event_bus, task_id, None).await.last(),
            Some(&(LifecycleState::Running, LifecycleState::Cancelled))
        );
    }

    /// Keeps task records in memory, and every state each save carried.
    #[derive(Default)]
    struct RecordingTaskStore {
        records: StdMutex<HashMap<TaskId, crate::execution::TaskRecord>>,
        saved_states: StdMutex<Vec<TaskState>>,
    }

    #[async_trait]
    impl crate::execution::TaskRecordStore for RecordingTaskStore {
        async fn save(
            &self,
            record: &crate::execution::TaskRecord,
        ) -> Result<(), crate::execution::TaskRecordStoreError> {
            self.saved_states.lock().unwrap().push(record.task.state);
            self.records
                .lock()
                .unwrap()
                .insert(record.task.id, record.clone());
            Ok(())
        }

        async fn list(
            &self,
        ) -> Result<crate::execution::StoredTaskRecords, crate::execution::TaskRecordStoreError>
        {
            Ok(crate::execution::StoredTaskRecords {
                records: self.records.lock().unwrap().values().cloned().collect(),
                unreadable: Vec::new(),
            })
        }

        async fn remove(
            &self,
            task_id: TaskId,
        ) -> Result<(), crate::execution::TaskRecordStoreError> {
            self.records.lock().unwrap().remove(&task_id);
            Ok(())
        }
    }

    fn recorded_runtime(
        factory: Arc<dyn BehaviorFactory>,
        store: &Arc<RecordingTaskStore>,
    ) -> (Arc<EventBus>, Runtime) {
        let event_bus = Arc::new(EventBus::new());
        let runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            factory,
        )
        .with_task_store(store.clone());
        (event_bus, runtime)
    }

    /// Completes at once, reporting that it checked its change twice and
    /// read [`checked_read`].
    struct CheckingFactory;

    fn checked_read() -> crate::repository::FileRead {
        crate::repository::FileRead {
            path: "src/lib.rs".into(),
            hash: "read".into(),
        }
    }

    #[async_trait]
    impl BehaviorFactory for CheckingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            struct Checking(TaskId, AgentId);
            #[async_trait]
            impl AgentBehavior for Checking {
                async fn execute(
                    &self,
                    _mailbox: &mut Mailbox,
                    _bus: &EventBus,
                ) -> Result<AgentOutput, SystemError> {
                    Ok(AgentOutput {
                        task_id: self.0,
                        agent_id: self.1,
                        changes: Vec::new(),
                        reasoning: String::new(),
                        token_usage: 1,
                        latency_ms: 1,
                        model: "test".into(),
                        snapshot_id: SnapshotId::new(),
                        change_checks: Some(crate::agent::ChangeCheckUse {
                            calls: 2,
                            passed: 1,
                            failed: 1,
                        }),
                        reads: vec![checked_read()],
                        bases: Default::default(),
                        coordinated: false,
                    })
                }
            }
            Ok(Box::new(Checking(task.id, agent_id)))
        }
    }

    #[tokio::test]
    async fn an_attempt_keeps_how_its_agent_checked_its_change() {
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(CheckingFactory),
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let attempt = &snapshot.timing(task_id).unwrap().attempts[0];
        assert_eq!(
            attempt.change_checks,
            Some(crate::agent::ChangeCheckUse {
                calls: 2,
                passed: 1,
                failed: 1
            })
        );
    }

    #[tokio::test]
    async fn the_workflow_gets_the_files_an_attempt_read() {
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow.clone(),
            Arc::new(CheckingFactory),
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;

        assert_eq!(*workflow.reads.lock().unwrap(), [vec![checked_read()]]);
    }

    #[tokio::test]
    async fn a_finished_task_keeps_a_record_with_its_evidence() {
        let store = Arc::new(RecordingTaskStore::default());
        let (_, mut runtime) = recorded_runtime(Arc::new(ImmediateFactory), &store);
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;

        assert_eq!(
            *store.saved_states.lock().unwrap(),
            [TaskState::Queued, TaskState::Running, TaskState::Merged],
            "saved when created, dispatched, and finished"
        );
        let record = store.records.lock().unwrap()[&task_id].clone();
        let attempts = record.timing.expect("the finished task's timing").attempts;
        assert_eq!(attempts[0].outcome, AttemptOutcome::Committed);
    }

    /// Keeps appended usage records in memory.
    #[derive(Default)]
    struct RecordingUsageLog(StdMutex<Vec<crate::execution::UsageRecord>>);

    #[async_trait]
    impl crate::execution::UsageLog for RecordingUsageLog {
        async fn append(
            &self,
            record: &crate::execution::UsageRecord,
        ) -> Result<(), crate::execution::UsageLogError> {
            self.0.lock().unwrap().push(record.clone());
            Ok(())
        }

        async fn read(
            &self,
        ) -> Result<crate::execution::LoggedUsage, crate::execution::UsageLogError> {
            Ok(crate::execution::LoggedUsage {
                records: self.0.lock().unwrap().clone(),
                unreadable: 0,
            })
        }
    }

    #[tokio::test]
    async fn a_usage_record_names_the_domain_the_scheduler_knows_its_task_by() {
        let log = Arc::new(RecordingUsageLog::default());
        let named = crate::scheduler::NamedDomains {
            domains: vec![("auth".into(), vec!["src/auth".into()])],
        };
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(2).with_named_domains(named))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(SpendingFactory { fail: None }),
        )
        .with_usage_log(log.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let mut merged = task();
        merged.context_refs = vec![koteli_shared::task::ContextRef {
            kind: koteli_shared::task::ContextKind::File,
            id: "src/auth/session.rs".into(),
            scope: koteli_shared::task::Scope::ReadWrite,
        }];
        let merged_id = merged.id;

        api.submit_task(merged).await.unwrap();
        wait_for_state(&api, merged_id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;

        let records = log.0.lock().unwrap().clone();
        assert_eq!(records[0].domain.as_deref(), Some("auth"));
    }

    #[tokio::test]
    async fn each_finished_task_logs_its_usage_once_but_a_stop_logs_nothing() {
        let log = Arc::new(RecordingUsageLog::default());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(2))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(SpendingFactory { fail: None }),
        )
        .with_usage_log(log.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let merged = task();
        let merged_id = merged.id;

        api.submit_task(merged).await.unwrap();
        wait_for_state(&api, merged_id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;

        let records = log.0.lock().unwrap().clone();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].task_id, merged_id);
        assert!(records[0].solved());
        let usage = records[0].attempts[0].usage.as_ref().unwrap();
        assert_eq!((usage.model_calls, usage.gateway_tokens), (1, 300));

        let log = Arc::new(RecordingUsageLog::default());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(WaitingFactory),
        )
        .with_usage_log(log.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let interrupted = task();
        let interrupted_id = interrupted.id;
        api.submit_task(interrupted).await.unwrap();
        wait_for_state(&api, interrupted_id, TaskState::Running).await;
        stop_runtime(&api, handle).await;

        assert!(log.0.lock().unwrap().is_empty(), "logged at the next start");
    }

    #[tokio::test]
    async fn a_cancelled_task_is_recorded_cancelled_but_a_stop_leaves_it_unfinished() {
        let store = Arc::new(RecordingTaskStore::default());
        let (_, mut runtime) = recorded_runtime(Arc::new(WaitingFactory), &store);
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let (cancelled, interrupted) = (task(), task());
        let (cancelled_id, interrupted_id) = (cancelled.id, interrupted.id);

        api.submit_task(cancelled).await.unwrap();
        wait_for_state(&api, cancelled_id, TaskState::Running).await;
        api.cancel_task(cancelled_id).await.unwrap();
        api.submit_task(interrupted).await.unwrap();
        wait_for_state(&api, interrupted_id, TaskState::Running).await;
        stop_runtime(&api, handle).await;

        let records = store.records.lock().unwrap();
        assert_eq!(records[&cancelled_id].task.state, TaskState::Cancelled);
        assert_eq!(records[&interrupted_id].task.state, TaskState::Running);
        let attempts = &records[&interrupted_id].timing.as_ref().unwrap().attempts;
        assert_eq!(
            attempts
                .iter()
                .map(|attempt| attempt.outcome)
                .collect::<Vec<_>>(),
            [AttemptOutcome::Running],
            "still unfinished, with the timing so far"
        );
    }

    /// Finishes its first agent at once; every later one waits until the
    /// runtime stops.
    #[derive(Default)]
    struct OnceThenWaitingFactory(AtomicUsize);

    #[async_trait]
    impl BehaviorFactory for OnceThenWaitingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                ImmediateFactory.create_behavior(task, agent_id).await
            } else {
                Ok(Box::new(WaitingBehavior))
            }
        }
    }

    #[tokio::test]
    async fn a_stopped_task_comes_back_interrupted_with_what_it_had_done() {
        let failed = vec![ValidationResult::failed("TypeCheck", false, "E0308")];
        let store = Arc::new(RecordingTaskStore::default());
        let factory = Arc::new(OnceThenWaitingFactory::default());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::with_results(vec![Ok(
                WorkflowResult::ValidationFailed {
                    results: failed.clone(),
                    is_fatal: false,
                    raised_risk: None,
                },
            )])),
            factory.clone(),
        )
        .with_task_store(store.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let mut retried = task();
        retried.budget.max_retries = 1;
        let retried_id = retried.id;

        api.submit_task(retried).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while factory.0.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the retry started");
        wait_for_state(&api, retried_id, TaskState::Running).await;
        stop_runtime(&api, handle).await;

        let record = store.records.lock().unwrap()[&retried_id].clone();
        assert_eq!(record.task.state, TaskState::Running);
        assert_eq!(record.checks, failed);

        let restarted_store = Arc::new(RecordingTaskStore::default());
        let (_, runtime) = recorded_runtime(Arc::new(ImmediateFactory), &restarted_store);
        let mut runtime = runtime.with_previous_tasks(vec![record]);
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        assert_eq!(snapshot.tasks()[&retried_id].state, TaskState::Failed);
        assert_eq!(snapshot.checks(retried_id), &failed[..]);
        let timing = snapshot.timing(retried_id).unwrap();
        assert!(timing.queued.is_some(), "the queue wait survives");
        assert_eq!(
            timing
                .attempts
                .iter()
                .map(|attempt| attempt.outcome)
                .collect::<Vec<_>>(),
            [
                AttemptOutcome::Retried,
                AttemptOutcome::Failed(FailureKind::Interrupted)
            ]
        );
        assert_eq!(timing.attempts[0].checks, failed);
        assert!(
            timing.attempts[0].usage.is_some(),
            "the finished attempt's spend reaches the usage log at restart"
        );
        let saved = restarted_store.records.lock().unwrap()[&retried_id].clone();
        assert_eq!(saved.checks, failed, "and the next restart shows it too");
    }

    #[tokio::test]
    async fn previous_tasks_come_back_finished_as_they_were_and_unfinished_as_interrupted() {
        use crate::execution::TaskRecord;
        let store = Arc::new(RecordingTaskStore::default());
        let mut dispatched = task();
        dispatched.state = TaskState::Running;
        let mut queued = task();
        queued.state = TaskState::Queued;
        let mut merged = task();
        merged.state = TaskState::Merged;
        let merged_checks = vec![ValidationResult::passed("TypeCheck", true)];
        let merged_timing = TaskTiming {
            queued: Some(Duration::from_millis(5)),
            attempts: Vec::new(),
        };
        let records = vec![
            TaskRecord::new(dispatched.clone()),
            TaskRecord::new(queued.clone()),
            TaskRecord::finished(
                merged.clone(),
                merged_checks.clone(),
                Some(merged_timing.clone()),
            ),
        ];
        let (event_bus, runtime) = recorded_runtime(Arc::new(ImmediateFactory), &store);
        let mut runtime = runtime.with_previous_tasks(records);
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });

        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        for id in [dispatched.id, queued.id] {
            assert_eq!(snapshot.tasks()[&id].state, TaskState::Failed);
            assert!(
                event_bus
                    .events_for_task(id)
                    .await
                    .iter()
                    .any(|record| matches!(
                        record.event,
                        Event::TaskFailed(_, SystemError::Task(TaskError::Interrupted))
                    ))
            );
            // Saved again as finished, so the next restart shows it too.
            let saved = store.records.lock().unwrap()[&id].clone();
            assert_eq!(saved.task.state, TaskState::Failed);
            assert!(saved.timing.is_some());
        }
        let attempts = &snapshot.timing(dispatched.id).unwrap().attempts;
        assert_eq!(
            attempts
                .iter()
                .map(|attempt| attempt.outcome)
                .collect::<Vec<_>>(),
            [AttemptOutcome::Failed(FailureKind::Interrupted)]
        );
        assert!(snapshot.timing(queued.id).unwrap().attempts.is_empty());

        assert_eq!(snapshot.tasks()[&merged.id].state, TaskState::Merged);
        assert_eq!(snapshot.checks(merged.id), &merged_checks[..]);
        assert_eq!(snapshot.timing(merged.id), Some(&merged_timing));
        assert!(
            event_bus.events_for_task(merged.id).await.is_empty(),
            "a finished task is history, not news"
        );
    }

    /// Holds a checkpoint per task id and nothing else.
    #[derive(Default)]
    struct SeededCheckpoints(StdMutex<HashSet<TaskId>>);

    #[async_trait]
    impl crate::execution::CheckpointStore for SeededCheckpoints {
        async fn save(
            &self,
            checkpoint: &crate::execution::WorkerCheckpoint,
        ) -> Result<(), crate::execution::CheckpointStoreError> {
            self.0.lock().unwrap().insert(checkpoint.task_id);
            Ok(())
        }
        async fn load(
            &self,
            _task_id: TaskId,
        ) -> Result<
            Option<crate::execution::WorkerCheckpoint>,
            crate::execution::CheckpointStoreError,
        > {
            Ok(None)
        }
        async fn task_ids(&self) -> Result<Vec<TaskId>, crate::execution::CheckpointStoreError> {
            Ok(self.0.lock().unwrap().iter().copied().collect())
        }
        async fn remove(
            &self,
            task_id: TaskId,
        ) -> Result<(), crate::execution::CheckpointStoreError> {
            self.0.lock().unwrap().remove(&task_id);
            Ok(())
        }
    }

    fn checkpointed_runtime(
        factory: Arc<dyn BehaviorFactory>,
        checkpoints: &Arc<SeededCheckpoints>,
    ) -> Runtime {
        Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(2))),
            Arc::new(ScriptedWorkflow::committed()),
            factory,
        )
        .with_checkpoint_store(checkpoints.clone())
    }

    #[tokio::test]
    async fn only_an_interrupted_task_keeps_its_checkpoint() {
        let checkpoints = Arc::new(SeededCheckpoints::default());
        let (cancelled, stopped) = (task(), task());
        let mut interrupted = task();
        interrupted.state = TaskState::Running;
        for id in [cancelled.id, stopped.id, interrupted.id] {
            checkpoints.0.lock().unwrap().insert(id);
        }
        let mut runtime = checkpointed_runtime(Arc::new(WaitingFactory), &checkpoints)
            .with_previous_tasks(vec![crate::execution::TaskRecord::new(interrupted.clone())]);
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(cancelled.clone()).await.unwrap();
        api.submit_task(stopped.clone()).await.unwrap();
        wait_for_state(&api, cancelled.id, TaskState::Running).await;
        wait_for_state(&api, stopped.id, TaskState::Running).await;
        api.cancel_task(cancelled.id).await.unwrap();
        stop_runtime(&api, handle).await;

        let kept = checkpoints.0.lock().unwrap().clone();
        assert!(
            !kept.contains(&cancelled.id),
            "a cancelled task is not resumed"
        );
        assert!(
            kept.contains(&stopped.id),
            "the daemon's stop interrupted it"
        );
        assert!(kept.contains(&interrupted.id), "restored as interrupted");
    }

    /// Fails at once with `error`.
    struct FailingFactory(SystemError);

    #[async_trait]
    impl BehaviorFactory for FailingFactory {
        async fn create_behavior(
            &self,
            _task: &Task,
            _agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            struct Failing(SystemError);
            #[async_trait]
            impl AgentBehavior for Failing {
                async fn execute(
                    &self,
                    _mailbox: &mut Mailbox,
                    _bus: &EventBus,
                ) -> Result<AgentOutput, SystemError> {
                    Err(self.0.clone())
                }
            }
            Ok(Box::new(Failing(self.0.clone())))
        }
    }

    #[tokio::test]
    async fn a_task_the_provider_could_not_serve_keeps_its_checkpoint() {
        use koteli_shared::error::{LLMError, ProviderErrorKind};
        for (error, kept, kind) in [
            (
                SystemError::LLM(LLMError::provider_error(
                    "inferx",
                    ProviderErrorKind::RateLimit,
                    Some(429),
                    None,
                    "all replicas at capacity",
                )),
                true,
                FailureKind::Provider,
            ),
            (
                SystemError::Agent(AgentError::SpawnFailed(
                    "backend think error: bad key".into(),
                )),
                false,
                FailureKind::Agent,
            ),
        ] {
            let checkpoints = Arc::new(SeededCheckpoints::default());
            let failing = task();
            checkpoints.0.lock().unwrap().insert(failing.id);
            let mut runtime = checkpointed_runtime(Arc::new(FailingFactory(error)), &checkpoints);
            let api = runtime.handle();
            let handle = tokio::spawn(async move { runtime.run().await });

            api.submit_task(failing.clone()).await.unwrap();
            wait_for_state(&api, failing.id, TaskState::Failed).await;
            let snapshot = api.snapshot().await.unwrap();
            stop_runtime(&api, handle).await;

            assert_eq!(
                checkpoints.0.lock().unwrap().contains(&failing.id),
                kept,
                "{kind:?}"
            );
            assert_eq!(
                snapshot.timing(failing.id).unwrap().attempts[0].outcome,
                AttemptOutcome::Failed(kind)
            );
        }
    }

    /// Holds a checkpoint per task id, and hands a minimal one back.
    #[derive(Default)]
    struct PresentCheckpoints(StdMutex<HashSet<TaskId>>);

    #[async_trait]
    impl crate::execution::CheckpointStore for PresentCheckpoints {
        async fn save(
            &self,
            checkpoint: &crate::execution::WorkerCheckpoint,
        ) -> Result<(), crate::execution::CheckpointStoreError> {
            self.0.lock().unwrap().insert(checkpoint.task_id);
            Ok(())
        }
        async fn load(
            &self,
            task_id: TaskId,
        ) -> Result<
            Option<crate::execution::WorkerCheckpoint>,
            crate::execution::CheckpointStoreError,
        > {
            Ok(self.0.lock().unwrap().contains(&task_id).then(|| {
                crate::execution::WorkerCheckpoint {
                    checkpoint_version: crate::execution::CHECKPOINT_VERSION,
                    asks_taken: 0,
                    task_id,
                    saved_at: Utc::now(),
                    turns: 1,
                    tokens_spent: 0,
                    messages: Vec::new(),
                    files: Vec::new(),
                    handed_off: Vec::new(),
                    disputes: None,
                }
            }))
        }
        async fn task_ids(&self) -> Result<Vec<TaskId>, crate::execution::CheckpointStoreError> {
            Ok(self.0.lock().unwrap().iter().copied().collect())
        }
        async fn remove(
            &self,
            task_id: TaskId,
        ) -> Result<(), crate::execution::CheckpointStoreError> {
            self.0.lock().unwrap().remove(&task_id);
            Ok(())
        }
    }

    /// Fails its first `outages` attempts on an unavailable provider, then
    /// completes; records whether each attempt was created or continued.
    struct OutageFactory {
        outages: usize,
        attempts: StdMutex<Vec<&'static str>>,
    }

    impl OutageFactory {
        fn new(outages: usize) -> Self {
            Self {
                outages,
                attempts: StdMutex::new(Vec::new()),
            }
        }

        fn attempt(
            &self,
            how: &'static str,
            task: &Task,
            agent_id: AgentId,
        ) -> Box<dyn AgentBehavior> {
            let mut attempts = self.attempts.lock().unwrap();
            attempts.push(how);
            if attempts.len() <= self.outages {
                struct Unavailable;
                #[async_trait]
                impl AgentBehavior for Unavailable {
                    async fn execute(
                        &self,
                        _mailbox: &mut Mailbox,
                        _bus: &EventBus,
                    ) -> Result<AgentOutput, SystemError> {
                        Err(SystemError::LLM(
                            koteli_shared::error::LLMError::provider_error(
                                "stub",
                                koteli_shared::error::ProviderErrorKind::RateLimit,
                                Some(503),
                                None,
                                "overloaded",
                            ),
                        ))
                    }
                }
                return Box::new(Unavailable);
            }
            Box::new(ImmediateBehavior {
                task_id: task.id,
                agent_id,
                reasoning: "done".into(),
            })
        }
    }

    #[async_trait]
    impl BehaviorFactory for OutageFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.attempt("create", task, agent_id))
        }

        async fn continue_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.attempt("continue", task, agent_id))
        }
    }

    fn outage_runtime(
        factory: Arc<OutageFactory>,
        checkpoints: &Arc<PresentCheckpoints>,
        limits: SuspensionLimits,
    ) -> Runtime {
        Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(2))),
            Arc::new(ScriptedWorkflow::committed()),
            factory,
        )
        .with_checkpoint_store(checkpoints.clone())
        .with_suspension_limits(limits)
    }

    #[tokio::test]
    async fn a_provider_outage_suspends_the_task_and_it_continues_when_it_ends() {
        let checkpoints = Arc::new(PresentCheckpoints::default());
        let factory = Arc::new(OutageFactory::new(2));
        let mut runtime = outage_runtime(
            factory.clone(),
            &checkpoints,
            SuspensionLimits {
                retry_after: Duration::from_millis(200),
                limit: Duration::from_secs(60),
            },
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        checkpoints.0.lock().unwrap().insert(task.id);

        api.submit_task(task.clone()).await.unwrap();
        wait_for_state(&api, task.id, TaskState::Suspended).await;
        wait_for_state(&api, task.id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        assert_eq!(
            factory.attempts.lock().unwrap().clone(),
            vec!["create", "continue", "continue"],
            "each try continues the suspended attempt"
        );
        let outcomes: Vec<_> = snapshot
            .timing(task.id)
            .unwrap()
            .attempts
            .iter()
            .map(|attempt| attempt.outcome)
            .collect();
        assert_eq!(
            &outcomes[..2],
            &[
                AttemptOutcome::Failed(FailureKind::Provider),
                AttemptOutcome::Failed(FailureKind::Provider)
            ],
            "recorded as older daemons read it"
        );
    }

    #[tokio::test]
    async fn an_outage_past_the_limit_or_without_a_checkpoint_fails_the_task() {
        for checkpointed in [true, false] {
            let checkpoints = Arc::new(PresentCheckpoints::default());
            let factory = Arc::new(OutageFactory::new(usize::MAX));
            let mut runtime = outage_runtime(
                factory.clone(),
                &checkpoints,
                SuspensionLimits {
                    retry_after: Duration::from_millis(20),
                    limit: Duration::from_millis(100),
                },
            );
            let api = runtime.handle();
            let handle = tokio::spawn(async move { runtime.run().await });
            let task = task();
            if checkpointed {
                checkpoints.0.lock().unwrap().insert(task.id);
            }

            api.submit_task(task.clone()).await.unwrap();
            wait_for_state(&api, task.id, TaskState::Failed).await;
            stop_runtime(&api, handle).await;

            let attempts = factory.attempts.lock().unwrap().len();
            if checkpointed {
                assert!(attempts >= 2, "it tried again until the limit: {attempts}");
                assert!(
                    checkpoints.0.lock().unwrap().contains(&task.id),
                    "kept for a later retry"
                );
            } else {
                assert_eq!(attempts, 1, "nothing to continue, so no suspension");
            }
        }
    }

    /// Fails its first `overflows` attempts with a full context window, then
    /// completes; offers a larger window when `larger`.
    struct OverflowFactory {
        overflows: usize,
        larger: bool,
        attempts: StdMutex<Vec<&'static str>>,
    }

    impl OverflowFactory {
        fn attempt(
            &self,
            how: &'static str,
            task: &Task,
            agent_id: AgentId,
        ) -> Box<dyn AgentBehavior> {
            let mut attempts = self.attempts.lock().unwrap();
            attempts.push(how);
            if attempts.len() <= self.overflows {
                struct Full;
                #[async_trait]
                impl AgentBehavior for Full {
                    async fn execute(
                        &self,
                        _mailbox: &mut Mailbox,
                        _bus: &EventBus,
                    ) -> Result<AgentOutput, SystemError> {
                        Err(SystemError::LLM(
                            koteli_shared::error::LLMError::ContextOverflow {
                                tokens: 9_000,
                                limit: 8_000,
                            },
                        ))
                    }
                }
                return Box::new(Full);
            }
            Box::new(ImmediateBehavior {
                task_id: task.id,
                agent_id,
                reasoning: "done".into(),
            })
        }
    }

    #[async_trait]
    impl BehaviorFactory for OverflowFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.attempt("create", task, agent_id))
        }
        async fn continue_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.attempt("continue", task, agent_id))
        }
        async fn reroute_for_context(&self, _task: &Task) -> Option<String> {
            self.larger
                .then(|| "continued on big (200000 tokens)".to_owned())
        }
    }

    #[tokio::test]
    async fn a_full_context_window_continues_once_on_a_larger_one() {
        for (overflows, larger, ends, attempts) in [
            (1, true, TaskState::Merged, vec!["create", "continue"]),
            (1, false, TaskState::Failed, vec!["create"]),
            (2, true, TaskState::Failed, vec!["create", "continue"]),
        ] {
            let checkpoints = Arc::new(PresentCheckpoints::default());
            let factory = Arc::new(OverflowFactory {
                overflows,
                larger,
                attempts: StdMutex::new(Vec::new()),
            });
            let mut runtime = Runtime::new(
                Arc::new(EventBus::new()),
                Arc::new(RwLock::new(Scheduler::new(2))),
                Arc::new(ScriptedWorkflow::committed()),
                factory.clone(),
            )
            .with_checkpoint_store(checkpoints.clone());
            let api = runtime.handle();
            let handle = tokio::spawn(async move { runtime.run().await });
            let task = task();
            checkpoints.0.lock().unwrap().insert(task.id);

            api.submit_task(task.clone()).await.unwrap();
            wait_for_state(&api, task.id, ends).await;
            stop_runtime(&api, handle).await;

            assert_eq!(
                factory.attempts.lock().unwrap().clone(),
                attempts,
                "overflows {overflows}, larger {larger}"
            );
        }
    }

    /// Each attempt ends as its script says: `overflow`, `stall`, or done;
    /// a re-route is offered when `reroutes`.
    struct ScriptedEndings {
        endings: Vec<&'static str>,
        reroutes: bool,
        attempts: StdMutex<Vec<&'static str>>,
    }

    impl ScriptedEndings {
        fn attempt(
            &self,
            how: &'static str,
            task: &Task,
            agent_id: AgentId,
        ) -> Box<dyn AgentBehavior> {
            let mut attempts = self.attempts.lock().unwrap();
            attempts.push(how);
            struct Ends(&'static str);
            #[async_trait]
            impl AgentBehavior for Ends {
                async fn execute(
                    &self,
                    _mailbox: &mut Mailbox,
                    _bus: &EventBus,
                ) -> Result<AgentOutput, SystemError> {
                    Err(match self.0 {
                        "overflow" => {
                            SystemError::LLM(koteli_shared::error::LLMError::ContextOverflow {
                                tokens: 9_000,
                                limit: 8_000,
                            })
                        }
                        _ => SystemError::Agent(koteli_shared::error::AgentError::Stalled(
                            "the same read_file call 3 times".into(),
                        )),
                    })
                }
            }
            match self.endings.get(attempts.len() - 1) {
                Some(ending) => Box::new(Ends(ending)),
                None => Box::new(ImmediateBehavior {
                    task_id: task.id,
                    agent_id,
                    reasoning: "done".into(),
                }),
            }
        }
    }

    #[async_trait]
    impl BehaviorFactory for ScriptedEndings {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.attempt("create", task, agent_id))
        }
        async fn continue_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.attempt("continue", task, agent_id))
        }
        async fn reroute_for_context(&self, _task: &Task) -> Option<String> {
            self.reroutes.then(|| "continued on big".to_owned())
        }
        async fn reroute_for_stall(&self, _task: &Task, reason: &str) -> Option<String> {
            self.reroutes
                .then(|| format!("stalled on small ({reason}); continued on balanced"))
        }
    }

    #[tokio::test]
    async fn a_stalled_attempt_continues_once_on_a_stronger_tier_beside_the_context_move() {
        for (endings, reroutes, ends, attempts) in [
            (
                vec!["stall"],
                true,
                TaskState::Merged,
                vec!["create", "continue"],
            ),
            (vec!["stall"], false, TaskState::Failed, vec!["create"]),
            (
                vec!["stall", "stall"],
                true,
                TaskState::Failed,
                vec!["create", "continue"],
            ),
            (
                vec!["overflow", "stall"],
                true,
                TaskState::Merged,
                vec!["create", "continue", "continue"],
            ),
        ] {
            let checkpoints = Arc::new(PresentCheckpoints::default());
            let factory = Arc::new(ScriptedEndings {
                endings: endings.clone(),
                reroutes,
                attempts: StdMutex::new(Vec::new()),
            });
            let mut runtime = Runtime::new(
                Arc::new(EventBus::new()),
                Arc::new(RwLock::new(Scheduler::new(2))),
                Arc::new(ScriptedWorkflow::committed()),
                factory.clone(),
            )
            .with_checkpoint_store(checkpoints.clone());
            let api = runtime.handle();
            let handle = tokio::spawn(async move { runtime.run().await });
            let task = task();
            checkpoints.0.lock().unwrap().insert(task.id);

            api.submit_task(task.clone()).await.unwrap();
            wait_for_state(&api, task.id, ends).await;
            stop_runtime(&api, handle).await;

            assert_eq!(
                factory.attempts.lock().unwrap().clone(),
                attempts,
                "{endings:?}, reroutes {reroutes}"
            );
        }
    }

    #[tokio::test]
    async fn a_suspended_task_can_be_cancelled_and_stays_cancelled() {
        let checkpoints = Arc::new(PresentCheckpoints::default());
        let factory = Arc::new(OutageFactory::new(usize::MAX));
        let mut runtime = outage_runtime(
            factory.clone(),
            &checkpoints,
            SuspensionLimits {
                retry_after: Duration::from_millis(300),
                limit: Duration::from_secs(60),
            },
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        checkpoints.0.lock().unwrap().insert(task.id);

        api.submit_task(task.clone()).await.unwrap();
        wait_for_state(&api, task.id, TaskState::Suspended).await;
        api.cancel_task(task.id).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let state = api
            .snapshot()
            .await
            .unwrap()
            .task(task.id)
            .map(|task| task.state);
        stop_runtime(&api, handle).await;

        assert_eq!(state, Some(TaskState::Cancelled));
        assert_eq!(
            factory.attempts.lock().unwrap().len(),
            1,
            "the timer did not wake it"
        );
    }

    /// Completes at once, recording for each attempt whether it was created
    /// or continued, and whether the task's checkpoint was there then.
    struct ContinuingFactory {
        checkpoints: Arc<SeededCheckpoints>,
        attempts: StdMutex<Vec<(&'static str, bool)>>,
    }

    impl ContinuingFactory {
        fn record(
            &self,
            how: &'static str,
            task: &Task,
            agent_id: AgentId,
        ) -> Box<dyn AgentBehavior> {
            let kept = self.checkpoints.0.lock().unwrap().contains(&task.id);
            self.attempts.lock().unwrap().push((how, kept));
            Box::new(ImmediateBehavior {
                task_id: task.id,
                agent_id,
                reasoning: "done".into(),
            })
        }
    }

    #[async_trait]
    impl BehaviorFactory for ContinuingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.record("create", task, agent_id))
        }

        async fn continue_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.record("continue", task, agent_id))
        }
    }

    fn failing(checks: &[&str]) -> Result<WorkflowResult, SystemError> {
        Ok(WorkflowResult::ValidationFailed {
            results: checks
                .iter()
                .map(|name| ValidationResult {
                    check_name: (*name).into(),
                    status: ValidationStatus::Failed,
                    is_hard: true,
                    message: None,
                    run: None,
                })
                .chain([ValidationResult::passed("UTF-8", true)])
                .collect(),
            is_fatal: false,
            raised_risk: None,
        })
    }

    #[tokio::test]
    async fn only_a_change_whose_reads_went_stale_continues_its_attempt() {
        use crate::workflow::READS_CHECK;
        let checkpoints = Arc::new(SeededCheckpoints::default());
        let factory = Arc::new(ContinuingFactory {
            checkpoints: checkpoints.clone(),
            attempts: StdMutex::new(Vec::new()),
        });
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::with_results(vec![
                failing(&[READS_CHECK]),
                failing(&[READS_CHECK, "TypeCheck"]),
            ])),
            factory.clone(),
        )
        .with_checkpoint_store(checkpoints.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        // As the first attempt's worker saved it.
        checkpoints.0.lock().unwrap().insert(task.id);

        api.submit_task(task.clone()).await.unwrap();
        wait_for_state(&api, task.id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;

        let attempts = factory.attempts.lock().unwrap().clone();
        assert_eq!(attempts.len(), 3);
        assert_eq!(attempts[1], ("continue", true));
        assert_eq!(
            attempts[2].0, "create",
            "a change that also failed another check starts over"
        );
    }

    /// Each attempt states one assumption, about `file:<n>` for the n-th
    /// attempt, then finishes.
    #[derive(Default)]
    struct AssumingFactory {
        attempts: StdMutex<usize>,
    }

    impl AssumingFactory {
        fn behavior(&self, task: &Task, agent_id: AgentId) -> Box<dyn AgentBehavior> {
            struct Assuming {
                n: usize,
                inner: ImmediateBehavior,
            }
            #[async_trait]
            impl AgentBehavior for Assuming {
                async fn execute(
                    &self,
                    mailbox: &mut Mailbox,
                    bus: &EventBus,
                ) -> Result<AgentOutput, SystemError> {
                    let tally = mailbox.assumptions().expect("a dispatched attempt's tally");
                    tally
                        .state(format!("file:{}", self.n), "holds", 7, 3)
                        .expect("stated");
                    self.inner.execute(mailbox, bus).await
                }
            }
            let mut attempts = self.attempts.lock().unwrap();
            let n = *attempts;
            *attempts += 1;
            Box::new(Assuming {
                n,
                inner: ImmediateBehavior {
                    task_id: task.id,
                    agent_id,
                    reasoning: "done".into(),
                },
            })
        }
    }

    #[async_trait]
    impl BehaviorFactory for AssumingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.behavior(task, agent_id))
        }

        async fn continue_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.behavior(task, agent_id))
        }
    }

    #[tokio::test]
    async fn a_handed_task_starts_holding_its_parents_assumptions() {
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(AssumingFactory::default()),
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let parent = TaskId::new();
        let mut task = task();
        task.brief.handoff = Some(koteli_shared::task::Handoff {
            from: parent,
            assumptions: vec![koteli_shared::task::HandedAssumption {
                id: format!("{parent}-a2"),
                entity: "rust:src/x.rs::helper#function".into(),
                statement: "returns u32".into(),
                world_version: 4,
                entity_version: 3,
            }],
            ..Default::default()
        });

        api.submit_task(task.clone()).await.unwrap();
        wait_for_state(&api, task.id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let held = &snapshot.timing(task.id).expect("timed").attempts[0].assumptions;
        let ids: Vec<(&str, Option<TaskId>)> = held
            .iter()
            .map(|assumption| (assumption.id.as_str(), assumption.from_task))
            .collect();
        let own = format!("{}-a1", task.id);
        assert_eq!(
            ids,
            [
                (format!("{parent}-a2").as_str(), Some(parent)),
                (own.as_str(), None),
            ]
        );
    }

    #[tokio::test]
    async fn a_continued_attempt_keeps_its_assumptions_and_a_fresh_one_starts_without() {
        use crate::workflow::READS_CHECK;
        let checkpoints = Arc::new(SeededCheckpoints::default());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::with_results(vec![
                failing(&[READS_CHECK]),
                failing(&[READS_CHECK, "TypeCheck"]),
            ])),
            Arc::new(AssumingFactory::default()),
        )
        .with_checkpoint_store(checkpoints.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        checkpoints.0.lock().unwrap().insert(task.id);

        api.submit_task(task.clone()).await.unwrap();
        wait_for_state(&api, task.id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let attempts = &snapshot.timing(task.id).expect("timed").attempts;
        let held: Vec<Vec<(String, String)>> = attempts
            .iter()
            .map(|attempt| {
                attempt
                    .assumptions
                    .iter()
                    .map(|assumption| {
                        let n = assumption.id.rsplit_once("-a").unwrap().1.to_owned();
                        (n, assumption.entity.clone())
                    })
                    .collect()
            })
            .collect();
        let pair = |n: &str, entity: &str| (n.to_owned(), entity.to_owned());
        assert_eq!(
            held,
            [
                vec![pair("1", "file:0")],
                // Continued after stale reads: it still relies on file:0.
                vec![pair("1", "file:0"), pair("2", "file:1")],
                // Started over: numbered on, holding none of the earlier.
                vec![pair("3", "file:2")],
            ]
        );
        assert_eq!(attempts[0].assumptions[0].world_version, 7);
    }

    /// A world whose table the test sets, naming who made each version
    /// and keeping the edges recorded.
    #[derive(Default)]
    struct FakeWorld {
        now: StdMutex<(u64, crate::world::EntityTable)>,
        makers: StdMutex<HashMap<u64, String>>,
        edges: StdMutex<Vec<crate::world::CausalEdge>>,
        /// The blocks each path's content holds, by path, whatever the
        /// content.
        blocks: StdMutex<HashMap<String, Vec<(String, String)>>>,
        /// What each entity was renamed to.
        renames: StdMutex<HashMap<String, String>>,
    }

    impl FakeWorld {
        /// `entity` last changed at `version`, the world now at `version`.
        fn set(&self, entity: &str, version: u64) {
            let mut table = crate::world::EntityTable::default();
            table.entities.insert(
                entity.into(),
                crate::world::EntityRecord {
                    kind: crate::world::EntityKind::RustSymbol,
                    path: "src/x.rs".into(),
                    span: None,
                    hash: format!("h{version}"),
                    version,
                },
            );
            *self.now.lock().unwrap() = (version, table);
        }

        fn edges(&self) -> Vec<(String, String)> {
            self.edges
                .lock()
                .unwrap()
                .iter()
                .map(|edge| {
                    assert_eq!(edge.kind, crate::world::CausalKind::InvalidatedBy);
                    (edge.from.clone(), edge.to.clone())
                })
                .collect()
        }

        /// `entity` last changed at `version`, holding block `hash`, and
        /// the world at `now`.
        fn set_hashed(&self, entity: &str, path: &str, hash: &str, version: u64, now: u64) {
            let mut table = crate::world::EntityTable::default();
            table.entities.insert(
                entity.into(),
                crate::world::EntityRecord {
                    kind: crate::world::EntityKind::RustSymbol,
                    path: path.into(),
                    span: None,
                    hash: hash.into(),
                    version,
                },
            );
            *self.now.lock().unwrap() = (now, table);
        }
    }

    #[async_trait]
    impl crate::assumption::EntityLookup for FakeWorld {
        async fn entities_now(
            &self,
        ) -> Result<(u64, crate::world::EntityTable), crate::world::WorldError> {
            Ok(self.now.lock().unwrap().clone())
        }
    }

    #[async_trait]
    impl crate::assumption::AssumptionWorld for FakeWorld {
        async fn made_by(&self, version: u64) -> Option<String> {
            self.makers.lock().unwrap().get(&version).cloned()
        }

        async fn record_edges(
            &self,
            edges: Vec<crate::world::CausalEdge>,
        ) -> Result<(), crate::world::WorldError> {
            self.edges.lock().unwrap().extend(edges);
            Ok(())
        }

        async fn renamed(&self, entity: &str) -> Option<String> {
            self.renames.lock().unwrap().get(entity).cloned()
        }

        async fn blocks_in(&self, path: &str, _: &[u8]) -> Vec<(String, String)> {
            self.blocks
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .unwrap_or_default()
        }
    }

    const HELPER: &str = "rust:src/x.rs::helper#function";

    type Told = Arc<StdMutex<Vec<koteli_shared::event::InvalidatedAssumption>>>;

    /// `assume`: states an assumption about [`HELPER`] at entity version 1,
    /// says so, and waits for its invalidation notice; `write`: commits at
    /// once.
    struct InvalidationFactory {
        assumed: mpsc::UnboundedSender<TaskId>,
        told: Told,
    }

    struct Assuming {
        task_id: TaskId,
        agent_id: AgentId,
        assumed: mpsc::UnboundedSender<TaskId>,
        told: Told,
    }

    #[async_trait]
    impl AgentBehavior for Assuming {
        async fn execute(
            &self,
            mailbox: &mut Mailbox,
            _: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            let tally = mailbox.assumptions().expect("tally");
            tally
                .state(HELPER.into(), "returns u32", 1, 1)
                .expect("stated");
            let _ = self.assumed.send(self.task_id);
            let mut receiver = mailbox.receiver().expect("receiver");
            loop {
                match receiver.recv().await {
                    Some(Message::AssumptionsInvalidated(notices)) => {
                        self.told.lock().unwrap().extend(notices);
                        return Ok(output(self.task_id, self.agent_id, Vec::new()));
                    }
                    Some(Message::Shutdown) | None => {
                        return Err(AgentError::SpawnFailed("cancelled".into()).into());
                    }
                    Some(_) => {}
                }
            }
        }
    }

    #[async_trait]
    impl BehaviorFactory for InvalidationFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            if task.description == "assume" {
                return Ok(Box::new(Assuming {
                    task_id: task.id,
                    agent_id,
                    assumed: self.assumed.clone(),
                    told: self.told.clone(),
                }));
            }
            Ok(Box::new(WritingBehavior(output(
                task.id,
                agent_id,
                vec![koteli_shared::event::FileChange {
                    path: "src/x.rs".into(),
                    old_hash: None,
                    new_content: b"new".to_vec(),
                    change_type: koteli_shared::event::ChangeType::Modify,
                }],
            ))))
        }
    }

    #[tokio::test]
    async fn a_commit_invalidates_what_another_running_task_assumed_about_it() {
        let event_bus = Arc::new(EventBus::new());
        let world = Arc::new(FakeWorld::default());
        world.set(HELPER, 1);
        let (assumed_tx, mut assumed_rx) = mpsc::unbounded_channel();
        let told: Told = Arc::new(StdMutex::new(Vec::new()));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(2))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(InvalidationFactory {
                assumed: assumed_tx,
                told: told.clone(),
            }),
        )
        .with_assumption_world(world.clone());
        let api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let handle = tokio::spawn(async move { runtime.run().await });
        let assuming = Task {
            description: "assume".into(),
            ..task()
        };
        let writing = Task {
            description: "write".into(),
            ..task()
        };
        let (assuming_id, writing_id) = (assuming.id, writing.id);

        api.submit_task(assuming).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), assumed_rx.recv())
            .await
            .unwrap()
            .unwrap();
        // The writer's commit changes the definition: the world advances
        // inside the commit, before the runtime hears of it.
        world.set(HELPER, 2);
        api.submit_task(writing).await.unwrap();
        wait_for_state(&api, writing_id, TaskState::Merged).await;
        wait_for_state(&api, assuming_id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let by = Some(format!("task {writing_id}"));
        let id = format!("{assuming_id}-a1");
        let notices = told.lock().unwrap().clone();
        assert_eq!(
            notices,
            vec![koteli_shared::event::InvalidatedAssumption {
                id: id.clone(),
                entity: HELPER.into(),
                statement: "returns u32".into(),
                world_version: 2,
                by: by.clone(),
            }]
        );
        assert_eq!(
            world.edges(),
            vec![(format!("assumption:{id}"), "world:2".into())]
        );
        let published = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::TaskAssumptionInvalidated {
                    task_id,
                    assumption,
                    world_version,
                    by,
                    ..
                }) = events.recv().await
                {
                    break (task_id, assumption, world_version, by);
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(published, (assuming_id, id, 2, by.clone()));
        let attempt = &snapshot.timing(assuming_id).expect("timed").attempts[0];
        assert_eq!(
            attempt.assumptions[0].state,
            crate::assumption::AssumptionState::Invalidated {
                invalidated_at: 2,
                by,
            }
        );
    }

    /// The first attempt assumes [`HELPER`] at entity version 1; the next
    /// keeps what it is told before its first turn, then restates it.
    #[derive(Default)]
    struct RestatingFactory {
        attempts: StdMutex<usize>,
        told: Told,
    }

    struct Restating {
        first: bool,
        told: Told,
        inner: ImmediateBehavior,
    }

    #[async_trait]
    impl AgentBehavior for Restating {
        async fn execute(
            &self,
            mailbox: &mut Mailbox,
            bus: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            let tally = mailbox.assumptions().expect("tally");
            if self.first {
                tally.state(HELPER.into(), "returns u32", 1, 1).unwrap();
            } else {
                let mut receiver = mailbox.receiver().expect("receiver");
                while let Ok(message) = receiver.try_recv() {
                    if let Message::AssumptionsInvalidated(notices) = message {
                        self.told.lock().unwrap().extend(notices);
                    }
                }
                tally.state(HELPER.into(), "returns u32", 3, 3).unwrap();
            }
            self.inner.execute(mailbox, bus).await
        }
    }

    impl RestatingFactory {
        fn behavior(&self, task: &Task, agent_id: AgentId) -> Box<dyn AgentBehavior> {
            let mut attempts = self.attempts.lock().unwrap();
            *attempts += 1;
            Box::new(Restating {
                first: *attempts == 1,
                told: self.told.clone(),
                inner: ImmediateBehavior {
                    task_id: task.id,
                    agent_id,
                    reasoning: "done".into(),
                },
            })
        }
    }

    #[async_trait]
    impl BehaviorFactory for RestatingFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.behavior(task, agent_id))
        }

        async fn continue_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(self.behavior(task, agent_id))
        }
    }

    #[tokio::test]
    async fn a_refused_assumption_continues_the_attempt_told_before_its_first_turn() {
        use crate::workflow::ASSUMPTIONS_CHECK;
        let world = Arc::new(FakeWorld::default());
        // An edit outside koteli changed the definition at v3.
        world.set(HELPER, 3);
        world
            .makers
            .lock()
            .unwrap()
            .insert(3, "outside koteli".into());
        let checkpoints = Arc::new(SeededCheckpoints::default());
        let factory = Arc::new(RestatingFactory::default());
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::with_results(vec![failing(&[
                ASSUMPTIONS_CHECK,
            ])])),
            factory.clone(),
        )
        .with_checkpoint_store(checkpoints.clone())
        .with_assumption_world(world.clone());
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        checkpoints.0.lock().unwrap().insert(task.id);

        api.submit_task(task.clone()).await.unwrap();
        wait_for_state(&api, task.id, TaskState::Merged).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let id = format!("{}-a1", task.id);
        let told = factory.told.lock().unwrap().clone();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            (
                told[0].id.as_str(),
                told[0].world_version,
                told[0].by.as_deref()
            ),
            (id.as_str(), 3, Some("outside koteli"))
        );
        assert_eq!(
            world.edges(),
            vec![(format!("assumption:{id}"), "world:3".into())]
        );
        let attempts = &snapshot.timing(task.id).expect("timed").attempts;
        assert_eq!(attempts.len(), 2);
        // Continued, it kept the assumption's id; restated, it is open at v3.
        let kept = &attempts[1].assumptions;
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].id, id);
        assert_eq!(kept[0].state, crate::assumption::AssumptionState::Open);
        assert_eq!(kept[0].entity_version, 3);
    }

    fn writing(paths: &[&str], parent: Option<TaskId>) -> Task {
        Task {
            context_refs: paths
                .iter()
                .map(|path| koteli_shared::task::ContextRef {
                    kind: koteli_shared::task::ContextKind::File,
                    id: (*path).into(),
                    scope: koteli_shared::task::Scope::ReadWrite,
                })
                .collect(),
            parent,
            ..task()
        }
    }

    #[tokio::test]
    async fn a_staged_steps_assumption_rolls_up_and_a_siblings_staged_change_invalidates_it() {
        use crate::assumption::{AssumptionState, AssumptionTally};
        const UTIL: &str = "rust:src/util.rs::helper#function";
        let world = Arc::new(FakeWorld::default());
        world.set_hashed(UTIL, "src/util.rs", "h1", 1, 3);
        let runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(AssumingFactory::default()),
        )
        .with_assumption_world(world.clone());
        let root = writing(&["src/lib.rs", "src/util.rs"], None);
        let assuming = writing(&["src/lib.rs"], Some(root.id));
        let rewriting = writing(&["src/util.rs"], Some(root.id));
        for task in [&root, &assuming, &rewriting] {
            runtime.tasks.write().await.insert(task.id, (*task).clone());
        }
        let stated = AssumptionTally::new(assuming.id, 0);
        stated.state(UTIL.into(), "returns 1", 3, 1).unwrap();
        stated
            .state("rust:src/lib.rs::run#function".into(), "its own file", 3, 1)
            .unwrap();
        let mut timing = TaskTiming::default();
        timing.begin_attempt(Duration::ZERO, Some(3));
        timing.attempts[0].assumptions = stated.snapshot();
        runtime
            .task_timing
            .write()
            .await
            .insert(assuming.id, timing);
        let root_tally = AssumptionTally::new(root.id, 0);
        runtime
            .live_assumptions
            .write()
            .await
            .insert(root.id, root_tally.clone());

        runtime.roll_up_assumptions(assuming.id).await;

        let rolled = root_tally.snapshot();
        assert_eq!(
            rolled.len(),
            1,
            "not the one about its own file: {rolled:?}"
        );
        assert_eq!(rolled[0].entity, UTIL);
        assert_eq!(rolled[0].from_step, Some(assuming.id));
        // The root's own `assume` and `withdraw` do not reach it.
        assert!(root_tally.withdraw(UTIL).is_err());

        let mut root_timing = TaskTiming::default();
        root_timing.begin_attempt(Duration::ZERO, Some(3));
        root_timing.attempts[0].assumptions = rolled.clone();
        runtime
            .task_timing
            .write()
            .await
            .insert(root.id, root_timing);
        let change = |content: &[u8]| koteli_shared::event::FileChange {
            path: "src/util.rs".into(),
            old_hash: None,
            new_content: content.to_vec(),
            change_type: koteli_shared::event::ChangeType::Modify,
        };

        // A sibling's change that leaves the definition's block alone.
        world
            .blocks
            .lock()
            .unwrap()
            .insert("src/util.rs".into(), vec![(UTIL.into(), "h1".into())]);
        let kept = runtime
            .invalidate_by_staged(root.id, AgentId::new(), &[change(b"same")], rolled.clone())
            .await;
        assert_eq!(kept[0].state, AssumptionState::Open);
        assert!(world.edges().is_empty());

        // One that rewrites it.
        world
            .blocks
            .lock()
            .unwrap()
            .insert("src/util.rs".into(), vec![(UTIL.into(), "h2".into())]);
        let marked = runtime
            .invalidate_by_staged(root.id, AgentId::new(), &[change(b"new")], rolled)
            .await;
        let by = format!("task {}'s staged change", rewriting.id);
        assert_eq!(
            marked[0].state,
            AssumptionState::Invalidated {
                invalidated_at: 3,
                by: Some(by.clone()),
            }
        );
        assert_eq!(
            world.edges(),
            vec![(
                format!("assumption:{}", marked[0].id),
                format!("task:{}", rewriting.id)
            )]
        );
        let recorded = runtime.task_timing.read().await[&root.id].attempts[0]
            .assumptions
            .clone();
        assert_eq!(recorded, marked, "listed on the root's attempt");
        let refused = crate::assumption::unresolved(&marked, &world.now.lock().unwrap().1, 3);
        assert_eq!(
            refused,
            [format!(
                "src/util.rs::helper#function \"returns 1\" assumed by step {} (changed at world v3 by {by})",
                assuming.id
            )]
        );
    }

    #[tokio::test]
    async fn another_commit_invalidates_a_rolled_up_assumption_with_no_notice_to_the_worker() {
        use crate::assumption::{AssumptionState, AssumptionTally};
        let world = Arc::new(FakeWorld::default());
        world.set(HELPER, 1);
        let (root, step) = (TaskId::new(), TaskId::new());
        let steps = AssumptionTally::new(step, 0);
        steps.state(HELPER.into(), "returns u32", 1, 1).unwrap();
        let tally = AssumptionTally::new(root, 0);
        tally.roll_up(step, steps.snapshot());
        let bus = EventBus::new();
        let mut events = bus.subscribe(crate::event::EventFilter::All);
        let (tx, mut rx) = mpsc::channel(4);
        world.set(HELPER, 2);

        super::assumptions::revalidate(
            world.as_ref(),
            &tally,
            Some("task other"),
            super::assumptions::Recipient {
                task_id: root,
                agent_id: AgentId::new(),
                mailbox: &tx,
                bus: &bus,
            },
        )
        .await;

        assert!(
            rx.try_recv().is_err(),
            "a step's assumption is not the worker's to restate"
        );
        assert!(matches!(
            tally.snapshot()[0].state,
            AssumptionState::Invalidated {
                invalidated_at: 2,
                ..
            }
        ));
        assert_eq!(
            world.edges(),
            vec![(format!("assumption:{step}-a1"), "world:2".into())]
        );
        let published = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Ok(Event::TaskAssumptionInvalidated { task_id, .. }) = events.recv().await {
                    break task_id;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(published, root, "published for the ancestor");
        // A continued attempt of the root drops it; its step rolls it up again.
        let continued = AssumptionTally::continuing(root, 0, &tally.snapshot());
        assert!(continued.is_empty());
    }

    #[tokio::test]
    async fn a_steer_that_changes_the_course_is_kept_with_the_attempt_and_its_edge() {
        use koteli_shared::message::AgentSteer;
        let world = Arc::new(FakeWorld::default());
        let runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(AssumingFactory::default()),
        )
        .with_assumption_world(world.clone());
        let (task, agent) = (TaskId::new(), AgentId::new());
        let (tx, mut rx) = mpsc::channel(8);
        runtime.agent_mailboxes.write().await.insert(agent, tx);
        runtime.running_agents.write().await.insert(agent, task);
        let mut timing = TaskTiming::default();
        timing.begin_attempt(Duration::ZERO, None);
        timing.attempts[0].outcome = AttemptOutcome::Committed;
        timing.begin_attempt(Duration::ZERO, None);
        runtime.task_timing.write().await.insert(task, timing);

        for steer in [
            AgentSteer::Interrupt,
            AgentSteer::Release,
            AgentSteer::Ask {
                text: format!("  use seconds {}", "x".repeat(300)),
            },
        ] {
            runtime
                .deliver_agent_message(agent, Message::Steer(steer))
                .await
                .unwrap();
        }

        let mut delivered = 0;
        while rx.try_recv().is_ok() {
            delivered += 1;
        }
        assert_eq!(delivered, 3, "every steer still reaches the worker");
        let steers = runtime.task_timing.read().await[&task].attempts[1]
            .steers
            .clone();
        let kept: Vec<&str> = steers.iter().map(|steer| steer.action.as_str()).collect();
        assert_eq!(kept, ["interrupt", "ask"], "a release lets it go on");
        let text = steers[1].text.as_deref().unwrap();
        assert!(text.starts_with("use seconds x"), "{text}");
        assert_eq!(
            text.chars().count(),
            super::timing::MAX_STEER_CHARS + 3,
            "cut, with an ellipsis"
        );
        let edges: Vec<(String, crate::world::CausalKind, String)> = world
            .edges
            .lock()
            .unwrap()
            .iter()
            .map(|edge| (edge.from.clone(), edge.kind, edge.to.clone()))
            .collect();
        let from = format!("attempt:{task}/2");
        assert_eq!(
            edges,
            [
                (
                    from.clone(),
                    crate::world::CausalKind::InterruptedBy,
                    format!("steer:{task}/2/1")
                ),
                (
                    from,
                    crate::world::CausalKind::InterruptedBy,
                    format!("steer:{task}/2/2")
                ),
            ]
        );
        assert_eq!(steers[0].label(2), "attempt 2: paused by a human");

        // A steer to an agent with no running task records nothing.
        let (idle, (tx, _rx)) = (AgentId::new(), mpsc::channel(1));
        runtime.agent_mailboxes.write().await.insert(idle, tx);
        runtime
            .deliver_agent_message(idle, Message::Steer(AgentSteer::Interrupt))
            .await
            .unwrap();
        assert_eq!(world.edges.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn an_assumption_follows_a_renamed_definition_and_stays_open() {
        use crate::assumption::{AssumptionState, AssumptionTally};
        const ASSIST: &str = "rust:src/x.rs::assist#function";
        let world = Arc::new(FakeWorld::default());
        world.set(HELPER, 1);
        let task = TaskId::new();
        let tally = AssumptionTally::new(task, 0);
        tally.state(HELPER.into(), "returns u32", 1, 1).unwrap();
        // The rename: helper gone, assist made at v2.
        world.set(ASSIST, 2);
        world
            .renames
            .lock()
            .unwrap()
            .insert(HELPER.into(), ASSIST.into());
        let bus = EventBus::new();
        let (tx, mut rx) = mpsc::channel(4);

        super::assumptions::revalidate(
            world.as_ref(),
            &tally,
            Some("task renamer"),
            super::assumptions::Recipient {
                task_id: task,
                agent_id: AgentId::new(),
                mailbox: &tx,
                bus: &bus,
            },
        )
        .await;

        let held = tally.snapshot();
        assert_eq!(held[0].entity, ASSIST);
        assert_eq!(held[0].entity_version, 2);
        assert_eq!(held[0].state, AssumptionState::Open);
        assert_eq!(held[0].id, format!("{task}-a1"), "the same assumption");
        match rx.try_recv() {
            Ok(Message::AssumptionsRenamed(renamed)) => {
                assert_eq!(
                    (renamed[0].from.as_str(), renamed[0].to.as_str()),
                    (HELPER, ASSIST)
                );
            }
            other => panic!("told of the rename once: {other:?}"),
        }
        assert!(rx.try_recv().is_err(), "nothing invalidated");
        assert!(world.edges.lock().unwrap().is_empty());

        // Without a recorded rename it vanished, and is invalidated.
        let other = AssumptionTally::new(task, 1);
        other
            .state("rust:src/x.rs::gone#function".into(), "is pure", 1, 1)
            .unwrap();
        super::assumptions::revalidate(
            world.as_ref(),
            &other,
            None,
            super::assumptions::Recipient {
                task_id: task,
                agent_id: AgentId::new(),
                mailbox: &tx,
                bus: &bus,
            },
        )
        .await;
        assert!(matches!(
            other.snapshot()[0].state,
            AssumptionState::Invalidated { .. }
        ));
    }

    #[tokio::test]
    async fn a_committed_task_loses_its_checkpoint() {
        let checkpoints = Arc::new(SeededCheckpoints::default());
        let committed = task();
        checkpoints.0.lock().unwrap().insert(committed.id);
        let mut runtime = checkpointed_runtime(Arc::new(ImmediateFactory), &checkpoints);
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(committed.clone()).await.unwrap();
        wait_for_state(&api, committed.id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;

        assert!(checkpoints.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_parent_waits_while_its_child_runs_and_runs_again_after() {
        let event_bus = Arc::new(EventBus::new());
        let factory = Arc::new(ManagingFactory::default());
        let executing = factory.executing.clone();
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(2))),
            Arc::new(ScriptedWorkflow::committed()),
            factory,
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let parent = task();
        let parent_id = parent.id;
        let parent_agent = running_parent(&api, parent, Some(&executing)).await;
        let mut child = task();
        child.owner = Some(parent_agent);
        let child_id = child.id;

        api.submit_child_task(parent_agent, child).await.unwrap();
        wait_for_state(&api, child_id, TaskState::Running).await;
        api.cancel_task(child_id).await.unwrap();

        use LifecycleState::*;
        assert_eq!(
            lifecycle_moves(&event_bus, parent_id, Some(parent_agent)).await,
            vec![
                (Created, Ready),
                (Ready, Running),
                (Running, Waiting),
                (Waiting, Running)
            ]
        );
        api.cancel_task(parent_id).await.unwrap();
        stop_runtime(&api, handle).await;
    }

    /// Start `parent` and return its agent, once its behavior executes when
    /// `executing` is given.
    async fn running_parent(
        runtime_api: &RuntimeHandle,
        parent: Task,
        executing: Option<&tokio::sync::Notify>,
    ) -> AgentId {
        let parent_id = parent.id;
        runtime_api.submit_task(parent).await.unwrap();
        wait_for_state(runtime_api, parent_id, TaskState::Running).await;
        if let Some(executing) = executing {
            tokio::time::timeout(Duration::from_secs(2), executing.notified())
                .await
                .expect("the parent executes");
        }
        runtime_api
            .snapshot()
            .await
            .unwrap()
            .running_agents()
            .iter()
            .find_map(|(agent, task)| (*task == parent_id).then_some(*agent))
            .expect("the parent runs on an agent")
    }

    #[tokio::test]
    async fn a_child_outside_its_parent_authority_is_refused() {
        let managing = Arc::new(ManagingFactory::default());
        let executing = managing.executing.clone();
        for (factory, parent) in [
            (managing as Arc<dyn BehaviorFactory>, "manager"),
            (Arc::new(WaitingFactory), "no authority"),
        ] {
            let scheduler = Arc::new(RwLock::new(Scheduler::new(2)));
            let workflow = Arc::new(ScriptedWorkflow::committed());
            let bus = Arc::new(EventBus::new());
            let mut runtime = Runtime::new(bus.clone(), scheduler, workflow, factory);
            let runtime_api = runtime.handle();
            let runtime_handle = tokio::spawn(async move { runtime.run().await });
            let executes = (parent == "manager").then_some(&*executing);
            let parent_agent = running_parent(&runtime_api, task(), executes).await;

            let mut shell = task();
            shell.tool_permissions.bash = true;
            let mut foreign = task();
            foreign.context_refs.push(koteli_shared::task::ContextRef {
                kind: koteli_shared::task::ContextKind::File,
                id: "src/x.rs".into(),
                scope: koteli_shared::task::Scope::ReadWrite,
            });
            for mut child in [shell, foreign] {
                child.owner = Some(parent_agent);
                let child_id = child.id;

                let refused = runtime_api.submit_child_task(parent_agent, child).await;

                let Err(RuntimeError::ChildOutsideAuthority { task_id, source }) = refused else {
                    panic!("{parent}: expected a refusal, got {refused:?}");
                };
                assert_eq!(task_id, child_id);
                if parent == "no authority" {
                    assert_eq!(source, AuthorityError::NoSpawnGrant(parent_agent));
                } else {
                    assert!(matches!(source, AuthorityError::Widens { .. }), "{source}");
                }
                let decisions: Vec<_> = bus
                    .events_for_task(child_id)
                    .await
                    .into_iter()
                    .filter_map(|record| match record.event {
                        Event::SecurityDecision(decision) => Some(decision),
                        _ => None,
                    })
                    .collect();
                assert_eq!(decisions.len(), 1, "{parent}: {decisions:?}");
                assert_eq!(
                    decisions[0].point,
                    koteli_shared::event::DecisionPoint::ChildAuthority
                );
                assert_eq!(decisions[0].agent, Some(parent_agent));
                assert_eq!(decisions[0].reason, source.to_string());
                assert!(
                    !runtime_api
                        .snapshot()
                        .await
                        .unwrap()
                        .tasks()
                        .contains_key(&child_id)
                );
            }

            stop_runtime(&runtime_api, runtime_handle).await;
        }
    }

    #[tokio::test]
    async fn a_chain_of_children_stops_at_the_configured_depth_and_cancels_as_one() {
        for max_depth in [2, 4] {
            let factory = Arc::new(ManagingFactory::default());
            let executing = factory.executing.clone();
            let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
            let workflow = Arc::new(ScriptedWorkflow::committed());
            let mut runtime = Runtime::new(Arc::new(EventBus::new()), scheduler, workflow, factory)
                .with_spawn_limits(SpawnLimits {
                    max_depth,
                    ..SpawnLimits::default()
                });
            let runtime_api = runtime.handle();
            let runtime_handle = tokio::spawn(async move { runtime.run().await });

            let root = task();
            let root_id = root.id;
            let mut parent_agent = running_parent(&runtime_api, root, Some(&executing)).await;
            let mut chain = vec![root_id];
            // WHY one slot: each parent yields it to its child, so the chain
            // runs to the bound without waiting on a free slot.
            for _ in 1..max_depth {
                let mut child = task();
                child.owner = Some(parent_agent);
                let child_id = runtime_api
                    .submit_child_task(parent_agent, child)
                    .await
                    .unwrap();
                wait_for_state(&runtime_api, child_id, TaskState::Running).await;
                tokio::time::timeout(Duration::from_secs(2), executing.notified())
                    .await
                    .expect("the child executes");
                parent_agent = agent_running(&runtime_api, child_id).await;
                chain.push(child_id);
            }

            let mut too_deep = task();
            too_deep.owner = Some(parent_agent);
            let refused = runtime_api.submit_child_task(parent_agent, too_deep).await;
            let Err(RuntimeError::ChildOutsideAuthority { source, .. }) = refused else {
                panic!("max_depth {max_depth}: expected a refusal, got {refused:?}");
            };
            assert_eq!(
                source,
                AuthorityError::TooDeep {
                    depth: max_depth + 1,
                    max: max_depth
                }
            );

            runtime_api.cancel_task(root_id).await.unwrap();
            for task_id in chain {
                wait_for_state(&runtime_api, task_id, TaskState::Cancelled).await;
            }
            stop_runtime(&runtime_api, runtime_handle).await;
        }
    }

    #[tokio::test]
    async fn an_implementer_starts_at_most_max_children_but_a_manager_runs_every_step() {
        for role in [Role::Implementer, Role::Manager] {
            let factory = Arc::new(ManagingFactory {
                role: Some(role),
                ..ManagingFactory::default()
            });
            let executing = factory.executing.clone();
            let scheduler = Arc::new(RwLock::new(Scheduler::new(4)));
            let workflow = Arc::new(ScriptedWorkflow::committed());
            let mut runtime = Runtime::new(Arc::new(EventBus::new()), scheduler, workflow, factory)
                .with_spawn_limits(SpawnLimits {
                    max_children: 2,
                    ..SpawnLimits::default()
                });
            let runtime_api = runtime.handle();
            let runtime_handle = tokio::spawn(async move { runtime.run().await });
            let parent_agent = running_parent(&runtime_api, task(), Some(&executing)).await;

            let mut submitted = Vec::new();
            for _ in 0..3 {
                let mut child = task();
                child.owner = Some(parent_agent);
                submitted.push(runtime_api.submit_child_task(parent_agent, child).await);
            }

            assert!(
                submitted[..2].iter().all(Result::is_ok),
                "{role:?}: {submitted:?}"
            );
            match role {
                Role::Implementer => {
                    let Err(RuntimeError::ChildOutsideAuthority { source, .. }) = &submitted[2]
                    else {
                        panic!("expected a refusal, got {:?}", submitted[2]);
                    };
                    assert_eq!(
                        *source,
                        AuthorityError::TooManyChildren {
                            agent: parent_agent,
                            max: 2
                        }
                    );
                }
                Role::Manager => assert!(submitted[2].is_ok(), "{:?}", submitted[2]),
            }
            stop_runtime(&runtime_api, runtime_handle).await;
        }
    }

    #[tokio::test]
    async fn a_child_ends_no_later_than_its_parent() {
        let factory = Arc::new(ManagingFactory::default());
        let executing = factory.executing.clone();
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(Arc::new(EventBus::new()), scheduler, workflow, factory);
        let runtime_api = runtime.handle();
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let mut parent = task();
        parent.budget.max_duration_secs = 60;
        let parent_agent = running_parent(&runtime_api, parent, Some(&executing)).await;

        let mut later = task();
        later.owner = Some(parent_agent);
        later.deadline = Some(Utc::now() + chrono::Duration::hours(1));
        let mut sooner = task();
        sooner.owner = Some(parent_agent);
        let sooner_deadline = Utc::now() + chrono::Duration::seconds(10);
        sooner.deadline = Some(sooner_deadline);
        let later_id = runtime_api
            .submit_child_task(parent_agent, later)
            .await
            .unwrap();
        let sooner_id = runtime_api
            .submit_child_task(parent_agent, sooner)
            .await
            .unwrap();

        let snapshot = runtime_api.snapshot().await.unwrap();
        let clamped = snapshot.task(later_id).unwrap().deadline.unwrap();
        assert!(
            clamped <= Utc::now() + chrono::Duration::seconds(60),
            "{clamped}"
        );
        assert!(
            clamped > Utc::now() + chrono::Duration::seconds(50),
            "{clamped}"
        );
        assert_eq!(
            snapshot.task(sooner_id).unwrap().deadline,
            Some(sooner_deadline)
        );
        stop_runtime(&runtime_api, runtime_handle).await;
    }

    async fn agent_running(runtime_api: &RuntimeHandle, task_id: TaskId) -> AgentId {
        runtime_api
            .snapshot()
            .await
            .unwrap()
            .running_agents()
            .iter()
            .find_map(|(agent, task)| (*task == task_id).then_some(*agent))
            .expect("the task runs on an agent")
    }

    /// How a root attempt of [`AbandoningFactory`] ends after it started
    /// its children.
    #[derive(Clone, Copy, Debug)]
    enum AttemptEnd {
        /// The agent fails.
        Error,
        /// The agent proposes a change that fails validation, retryably.
        Retried,
        /// The agent proposes a change that fails validation fatally.
        Rejected,
    }

    /// A root task whose agent starts a child that merges and one that
    /// waits, then ends its attempt as `end` says; every child task runs
    /// [`ImmediateBehavior`] or [`WaitingBehavior`] by its description.
    struct AbandoningFactory {
        runtime: std::sync::OnceLock<RuntimeHandle>,
        end: AttemptEnd,
        children: Arc<StdMutex<Vec<TaskId>>>,
    }

    struct AbandoningBehavior {
        authority: Authority,
        task_id: TaskId,
        runtime: RuntimeHandle,
        end: AttemptEnd,
        children: Arc<StdMutex<Vec<TaskId>>>,
    }

    #[async_trait]
    impl AgentBehavior for AbandoningBehavior {
        async fn execute(
            &self,
            _mailbox: &mut Mailbox,
            _bus: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            let agent = self.authority.agent;
            for description in ["finishes", "waits"] {
                let mut child = task();
                child.description = description.into();
                child.owner = Some(agent);
                let child_id = self
                    .runtime
                    .submit_child_task(agent, child)
                    .await
                    .map_err(|error| SystemError::Internal(error.to_string()))?;
                let wanted = if description == "finishes" {
                    TaskState::Merged
                } else {
                    TaskState::Running
                };
                wait_for_state(&self.runtime, child_id, wanted).await;
                self.children.lock().unwrap().push(child_id);
            }
            match self.end {
                AttemptEnd::Error => Err(SystemError::Internal("the parent broke".into())),
                AttemptEnd::Retried | AttemptEnd::Rejected => Ok(AgentOutput {
                    task_id: self.task_id,
                    agent_id: agent,
                    changes: Vec::new(),
                    reasoning: "proposal".into(),
                    token_usage: 1,
                    latency_ms: 1,
                    model: "test".into(),
                    snapshot_id: SnapshotId::new(),
                    change_checks: None,
                    reads: Vec::new(),
                    bases: Default::default(),
                    coordinated: false,
                }),
            }
        }

        fn authority(&self) -> Option<&Authority> {
            Some(&self.authority)
        }
    }

    #[async_trait]
    impl BehaviorFactory for AbandoningFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            if task.parent.is_some() {
                return Ok(if task.description == "finishes" {
                    Box::new(ImmediateBehavior {
                        task_id: task.id,
                        agent_id,
                        reasoning: "done".into(),
                    })
                } else {
                    Box::new(WaitingBehavior)
                });
            }
            let plan = ExecutionPlan {
                decision: ModeDecision {
                    mode: ExecutionMode::SmallMultiAgent,
                    runs_as: ExecutionShape::Coordinator,
                    reasons: Vec::new(),
                    unresolved: Vec::new(),
                },
                steps: Vec::new(),
            };
            Ok(Box::new(AbandoningBehavior {
                authority: Authority::compile(task, &plan, agent_id),
                task_id: task.id,
                runtime: self.runtime.get().expect("runtime installed").clone(),
                end: self.end,
                children: self.children.clone(),
            }))
        }
    }

    /// Fails the root task's first proposal as `end` says; commits the rest.
    struct FailsFirstRootProposal {
        end: AttemptEnd,
        failed: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl WorkflowDriver for FailsFirstRootProposal {
        async fn complete_task(
            &self,
            task: &Task,
            _agent_id: AgentId,
            _based_on_snapshot: SnapshotId,
            _proposed: crate::workflow::Proposed,
            _reasoning: String,
            _waits: &WaitClock,
        ) -> Result<WorkflowResult, SystemError> {
            if task.parent.is_none() && !self.failed.swap(true, Ordering::SeqCst) {
                return Ok(WorkflowResult::ValidationFailed {
                    results: vec![ValidationResult {
                        check_name: "test".into(),
                        status: ValidationStatus::Failed,
                        is_hard: false,
                        message: Some("broken".into()),
                        run: None,
                    }],
                    is_fatal: matches!(self.end, AttemptEnd::Rejected),
                    raised_risk: None,
                });
            }
            Ok(WorkflowResult::Committed {
                commit: CommitId::new(),
                checks: Vec::new(),
                rebased: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn an_attempt_that_ends_without_a_commit_cancels_its_running_children() {
        for (end, parent_ends) in [
            (AttemptEnd::Error, None),
            (AttemptEnd::Rejected, Some(TaskState::Failed)),
            (AttemptEnd::Retried, None),
        ] {
            let children = Arc::new(StdMutex::new(Vec::new()));
            let factory = Arc::new(AbandoningFactory {
                runtime: std::sync::OnceLock::new(),
                end,
                children: children.clone(),
            });
            let workflow = Arc::new(FailsFirstRootProposal {
                end,
                failed: Default::default(),
            });
            let scheduler = Arc::new(RwLock::new(Scheduler::new(4)));
            let mut runtime = Runtime::new(
                Arc::new(EventBus::new()),
                scheduler,
                workflow,
                factory.clone(),
            );
            let runtime_api = runtime.handle();
            assert!(factory.runtime.set(runtime_api.clone()).is_ok());
            let runtime_handle = tokio::spawn(async move { runtime.run().await });
            let mut root = task();
            // WHY no retries for an agent error: it ends the task at once,
            // and only a validation failure is retried.
            root.budget.max_retries = 1;
            let root_id = root.id;
            runtime_api.submit_task(root).await.unwrap();

            let [finished, waiting] = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let first = children.lock().unwrap().get(..2).map(<[TaskId]>::to_vec);
                    if let Some(first) = first {
                        return [first[0], first[1]];
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the first attempt starts both children");

            wait_for_state(&runtime_api, waiting, TaskState::Cancelled).await;
            let snapshot = runtime_api.snapshot().await.unwrap();
            assert_eq!(
                snapshot.task(finished).unwrap().state,
                TaskState::Merged,
                "{end:?}: a merged child stays merged"
            );
            if let Some(parent_ends) = parent_ends {
                wait_for_state(&runtime_api, root_id, parent_ends).await;
            }
            stop_runtime(&runtime_api, runtime_handle).await;
        }
    }

    #[tokio::test]
    async fn submission_does_not_hold_scheduler_while_reading_task_registry() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(ScriptedWorkflow::committed());
        let mut runtime = Runtime::new(
            event_bus,
            scheduler.clone(),
            workflow,
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let tasks = runtime.tasks.clone();
        let dependency = task();
        let dependency_id = dependency.id;
        scheduler.write().await.register_task(&dependency).unwrap();
        tasks.write().await.insert(dependency_id, dependency);

        let mut dependent = task();
        dependent.dependencies.push(dependency_id);
        let dependent_id = dependent.id;
        let tasks_guard = tasks.write().await;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        let submission_api = runtime_api.clone();
        let submission = tokio::spawn(async move { submission_api.submit_task(dependent).await });

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if scheduler.read().await.dag().contains_node(dependent_id) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        drop(tasks_guard);
        assert_eq!(submission.await.unwrap(), Ok(dependent_id));
        stop_runtime(&runtime_api, runtime_handle).await;
    }

    /// Completes normally after `delay`, ignoring a shutdown request.
    struct SlowCompletingBehavior {
        task_id: TaskId,
        agent_id: AgentId,
        delay: Duration,
    }

    #[async_trait]
    impl AgentBehavior for SlowCompletingBehavior {
        async fn execute(
            &self,
            _mailbox: &mut Mailbox,
            _bus: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            tokio::time::sleep(self.delay).await;
            Ok(AgentOutput {
                task_id: self.task_id,
                agent_id: self.agent_id,
                changes: Vec::new(),
                reasoning: "done".into(),
                token_usage: 1,
                latency_ms: 1,
                model: "test".into(),
                snapshot_id: SnapshotId::new(),
                change_checks: None,
                reads: Vec::new(),
                bases: Default::default(),
                coordinated: false,
            })
        }
    }

    struct SlowFactory(Duration);

    #[async_trait]
    impl BehaviorFactory for SlowFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Ok(Box::new(SlowCompletingBehavior {
                task_id: task.id,
                agent_id,
                delay: self.0,
            }))
        }
    }

    /// A slow behavior that keeps each attempt's retry feedback.
    struct FeedbackFactory(Arc<StdMutex<Vec<Vec<String>>>>);

    #[async_trait]
    impl BehaviorFactory for FeedbackFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            self.0.lock().unwrap().push(task.retry_feedback.clone());
            Ok(Box::new(SlowCompletingBehavior {
                task_id: task.id,
                agent_id,
                delay: Duration::from_millis(400),
            }))
        }
    }

    /// F25: what the human asked a rejected attempt reaches its retry, in
    /// the one feedback entry that attempt adds.
    #[tokio::test]
    async fn a_steer_to_a_rejected_attempt_reaches_its_retry() {
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![
            Ok(WorkflowResult::ValidationFailed {
                results: vec![ValidationResult {
                    check_name: "Lint".into(),
                    status: ValidationStatus::Failed,
                    is_hard: false,
                    message: Some("manual checked division".into()),
                    run: None,
                }],
                is_fatal: false,
                raised_risk: None,
            }),
            Ok(WorkflowResult::Committed {
                commit: CommitId::new(),
                checks: Vec::new(),
                rebased: Vec::new(),
            }),
        ]));
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow,
            Arc::new(FeedbackFactory(seen.clone())),
        );
        let api = runtime.handle();
        let task = task();
        let task_id = task.id;
        let handle = tokio::spawn(async move { runtime.run().await });
        api.submit_task(task).await.unwrap();

        let agent = loop {
            let snapshot = api.snapshot().await.unwrap();
            if let Some((agent, _)) = snapshot
                .running_agents()
                .iter()
                .find(|(_, running)| **running == task_id)
            {
                break *agent;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        api.send_to_agent(
            agent,
            Message::Steer(koteli_shared::message::AgentSteer::Ask {
                text: "add a STEERED doc comment".into(),
            }),
        )
        .await
        .unwrap();
        wait_for_state(&api, task_id, TaskState::Merged).await;

        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "one retry: {seen:?}");
        assert_eq!(seen[1].len(), 1, "one entry per rejected attempt");
        let feedback = &seen[1][0];
        assert!(feedback.contains("manual checked division"), "{feedback}");
        assert!(feedback.contains("add a STEERED doc comment"), "{feedback}");
        stop_runtime(&api, handle).await;
    }

    fn slow_runtime(delay: Duration) -> (Arc<EventBus>, Runtime) {
        let event_bus = Arc::new(EventBus::new());
        let runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(SlowFactory(delay)),
        );
        (event_bus, runtime)
    }

    /// Runs a task whose every attempt takes about 600 ms and is rejected
    /// with a new message, with `budget_secs` of time; its end state and
    /// attempts.
    async fn slow_rejected(budget_secs: u64) -> (TaskState, Vec<AttemptTiming>) {
        let rejected = |message: &str| {
            Ok(WorkflowResult::ValidationFailed {
                results: vec![ValidationResult::failed("Tests", false, message)],
                is_fatal: false,
                raised_risk: None,
            })
        };
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::with_results(vec![
                rejected("1 failed"),
                rejected("2 failed"),
            ])),
            Arc::new(SlowFactory(Duration::from_millis(600))),
        );
        let api = runtime.handle();
        let mut slow = task();
        slow.budget.max_duration_secs = budget_secs;
        slow.budget.max_retries = 3;
        let task_id = slow.id;
        let handle = tokio::spawn(async move { runtime.run().await });
        api.submit_task(slow).await.unwrap();
        let state = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let state = api.snapshot().await.unwrap().tasks()[&task_id].state;
                if state.is_terminal() {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the task ended");
        let attempts = api
            .snapshot()
            .await
            .unwrap()
            .timing(task_id)
            .unwrap()
            .attempts
            .clone();
        stop_runtime(&api, handle).await;
        (state, attempts)
    }

    #[tokio::test]
    async fn a_retry_the_time_left_cannot_cover_is_refused_as_a_budget_failure() {
        let (state, attempts) = slow_rejected(1).await;
        assert_eq!(state, TaskState::Failed);
        assert_eq!(
            attempts
                .iter()
                .map(|attempt| attempt.outcome)
                .collect::<Vec<_>>(),
            [AttemptOutcome::Failed(FailureKind::Budget)],
            "about 400 ms left is less than the 600 ms attempt, so no retry ran"
        );
    }

    #[tokio::test]
    async fn a_retry_the_time_left_covers_runs() {
        let (state, attempts) = slow_rejected(30).await;
        assert_eq!(state, TaskState::Merged);
        assert_eq!(attempts.len(), 3);
    }

    #[tokio::test]
    async fn queue_wait_is_not_charged_to_the_execution_budget() {
        let (_bus, mut runtime) = slow_runtime(Duration::from_millis(700));
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let mut first = task();
        first.budget.max_duration_secs = 1;
        let mut second = task();
        second.budget.max_duration_secs = 1;
        let (first_id, second_id) = (first.id, second.id);

        // One worker: the second task waits ~0.7s, then needs ~0.7s of its 1s.
        api.submit_task(first).await.unwrap();
        api.submit_task(second).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1800)).await;

        let snapshot = api.snapshot().await.unwrap();
        assert_eq!(snapshot.task(first_id).unwrap().state, TaskState::Merged);
        assert_eq!(snapshot.task(second_id).unwrap().state, TaskState::Merged);
        stop_runtime(&api, handle).await;
    }

    #[tokio::test]
    async fn execution_beyond_the_budget_still_times_out() {
        let (_bus, mut runtime) = slow_runtime(Duration::from_millis(1500));
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let mut slow = task();
        slow.budget.max_duration_secs = 1;
        let slow_id = slow.id;

        api.submit_task(slow).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1300)).await;

        let snapshot = api.snapshot().await.unwrap();
        assert_eq!(snapshot.task(slow_id).unwrap().state, TaskState::Failed);
        let attempts = &snapshot.timing(slow_id).unwrap().attempts;
        assert_eq!(attempts.len(), 1);
        assert_eq!(
            attempts[0].outcome,
            AttemptOutcome::Failed(FailureKind::Deadline)
        );
        assert!(attempts[0].agent.unwrap() >= Duration::from_millis(900));
        stop_runtime(&api, handle).await;
    }

    #[tokio::test]
    async fn agent_finishing_after_cancellation_fails_the_task_once() {
        let (event_bus, mut runtime) = slow_runtime(Duration::from_millis(200));
        let api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let task = task();
        let task_id = task.id;
        let handle = tokio::spawn(async move { runtime.run().await });

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Running).await;
        api.cancel_task(task_id).await.unwrap();

        let mut failures = Vec::new();
        while let Ok(Ok(event)) =
            tokio::time::timeout(Duration::from_millis(500), events.recv()).await
        {
            if let Event::TaskFailed(id, error) = event
                && id == task_id
            {
                failures.push(error);
            }
        }
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(matches!(
            failures[0],
            SystemError::Task(TaskError::Cancelled { .. })
        ));
        let snapshot = api.snapshot().await.unwrap();
        assert_eq!(snapshot.task(task_id).unwrap().state, TaskState::Cancelled);
        // The agent finished after the cancel; its attempt stays cancelled.
        assert_eq!(
            snapshot.timing(task_id).unwrap().attempts[0].outcome,
            AttemptOutcome::Cancelled
        );
        stop_runtime(&api, handle).await;
    }

    /// Takes `delay` to create, then completes at once; `None` fails creation.
    struct SlowCreationFactory(Option<Duration>);

    #[async_trait]
    impl BehaviorFactory for SlowCreationFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            let Some(delay) = self.0 else {
                return Err("no provider configured".into());
            };
            tokio::time::sleep(delay).await;
            Ok(Box::new(ImmediateBehavior {
                task_id: task.id,
                agent_id,
                reasoning: "done".into(),
            }))
        }
    }

    fn creation_runtime(delay: Option<Duration>) -> (Arc<EventBus>, Runtime) {
        let event_bus = Arc::new(EventBus::new());
        let runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(SlowCreationFactory(delay)),
        );
        (event_bus, runtime)
    }

    #[tokio::test]
    async fn runtime_answers_while_an_agent_behavior_is_being_created() {
        let (_bus, mut runtime) = creation_runtime(Some(Duration::from_millis(500)));
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        let quick = Duration::from_millis(200);
        tokio::time::timeout(quick, api.submit_task(task))
            .await
            .expect("submission waited for behavior creation")
            .unwrap();
        let snapshot = tokio::time::timeout(quick, api.snapshot())
            .await
            .expect("snapshot waited for behavior creation")
            .unwrap();
        assert_eq!(snapshot.task(task_id).unwrap().state, TaskState::Running);

        wait_for_state(&api, task_id, TaskState::Merged).await;
        stop_runtime(&api, handle).await;
    }

    #[tokio::test]
    async fn failed_behavior_creation_fails_the_task_and_frees_the_agent() {
        let (event_bus, mut runtime) = creation_runtime(None);
        let api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let handle = tokio::spawn(async move { runtime.run().await });
        let task = task();
        let task_id = task.id;

        api.submit_task(task).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Failed).await;

        let failure = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::TaskFailed(id, error)) = events.recv().await
                    && id == task_id
                {
                    break error;
                }
            }
        })
        .await
        .unwrap();
        assert!(
            failure.to_string().contains("behavior creation failed"),
            "{failure}"
        );
        let snapshot = api.snapshot().await.unwrap();
        assert!(snapshot.running_agents().is_empty());
        assert_eq!(snapshot.agent_mailbox_count(), 0);
        let attempt = &snapshot.timing(task_id).unwrap().attempts[0];
        assert_eq!(attempt.outcome, AttemptOutcome::Failed(FailureKind::Agent));
        assert!(attempt.workflow.is_none());
        stop_runtime(&api, handle).await;
    }

    /// Refuses every attempt because its spend budget is spent.
    struct SpentBudgetFactory;

    #[async_trait]
    impl BehaviorFactory for SpentBudgetFactory {
        async fn create_behavior(
            &self,
            _task: &Task,
            _agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            Err(Box::new(crate::agent::BudgetRefusal(
                "spent $0.30 of $0.30".into(),
            )))
        }
    }

    #[tokio::test]
    async fn an_attempt_refused_for_its_spend_budget_fails_for_its_budget() {
        let mut runtime = Runtime::new(
            Arc::new(EventBus::new()),
            Arc::new(RwLock::new(Scheduler::new(1))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(SpentBudgetFactory),
        );
        let api = runtime.handle();
        let handle = tokio::spawn(async move { runtime.run().await });
        let mut refused = task();
        refused.budget.max_retries = 2;
        let task_id = refused.id;

        api.submit_task(refused).await.unwrap();
        wait_for_state(&api, task_id, TaskState::Failed).await;
        let snapshot = api.snapshot().await.unwrap();
        stop_runtime(&api, handle).await;

        let attempts = &snapshot.timing(task_id).unwrap().attempts;
        assert_eq!(attempts.len(), 1, "a refusal is not retried");
        assert_eq!(
            attempts[0].outcome,
            AttemptOutcome::Failed(FailureKind::Budget)
        );
    }

    #[tokio::test]
    async fn coordinator_cancellation_never_waits_on_its_own_full_command_queue() {
        let (_bus, mut runtime) = slow_runtime(Duration::from_secs(60));
        let coordinator = AgentId::new();
        let mut parent = task();
        parent.state = TaskState::Running;
        let mut running_child = task();
        running_child.owner = Some(coordinator);
        let mut merged_child = task();
        merged_child.owner = Some(coordinator);
        merged_child.state = TaskState::Merged;
        let (parent_id, running_id, merged_id) = (parent.id, running_child.id, merged_child.id);
        {
            let mut tasks = runtime.tasks.write().await;
            for task in [parent, running_child, merged_child] {
                tasks.insert(task.id, task);
            }
        }
        runtime
            .running_agents
            .write()
            .await
            .insert(coordinator, parent_id);
        let (mailbox, _mailbox_rx) = mpsc::channel(1);
        runtime
            .agent_mailboxes
            .write()
            .await
            .insert(coordinator, mailbox);
        // No actor drains the queue here, exactly as while it runs this cancel.
        while runtime
            .cmd_tx
            .try_send(RuntimeCommand::Snapshot {
                reply: oneshot::channel().0,
            })
            .is_ok()
        {}

        tokio::time::timeout(
            Duration::from_secs(2),
            runtime.handle_cancel_task(parent_id),
        )
        .await
        .expect("cancellation blocked on the runtime's own command queue")
        .unwrap();

        let tasks = runtime.tasks.read().await;
        assert_eq!(tasks[&parent_id].state, TaskState::Cancelled);
        assert_eq!(tasks[&running_id].state, TaskState::Cancelled);
        assert_eq!(tasks[&merged_id].state, TaskState::Merged);
    }

    #[tokio::test]
    async fn failed_dependency_cancels_registered_dependent() {
        let fatal_failure = Ok(WorkflowResult::ValidationFailed {
            results: vec![ValidationResult {
                check_name: "fatal".into(),
                status: ValidationStatus::Failed,
                is_hard: true,
                message: Some("cannot continue".into()),
                run: None,
            }],
            is_fatal: true,
            raised_risk: None,
        });
        let workflow = Arc::new(ScriptedWorkflow::with_results(vec![fatal_failure]));
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler,
            workflow.clone(),
            Arc::new(ImmediateFactory),
        );
        let runtime_api = runtime.handle();
        let dependency = task();
        let dependency_id = dependency.id;
        let mut dependent = task();
        dependent.dependencies.push(dependency_id);
        let dependent_id = dependent.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        runtime_api.submit_task(dependency).await.unwrap();
        runtime_api.submit_task(dependent).await.unwrap();

        wait_for_state(&runtime_api, dependency_id, TaskState::Failed).await;
        wait_for_state(&runtime_api, dependent_id, TaskState::Cancelled).await;
        assert_eq!(workflow.calls.load(Ordering::SeqCst), 1);
        assert!(
            event_bus
                .events_for_task(dependent_id)
                .await
                .iter()
                .any(|record| matches!(
                    record.event,
                    Event::TaskFailed(_, SystemError::Task(TaskError::DependencyFailed { .. }))
                ))
        );

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[test]
    fn spent_under_sums_a_tasks_tree_counting_a_running_attempt_once() {
        let calls = |model_calls| AttemptUsage {
            model_calls,
            ..AttemptUsage::default()
        };
        let attempt = |outcome, usage| AttemptTiming {
            agent: None,
            human_wait: Duration::ZERO,
            workflow: None,
            checks: Vec::new(),
            outcome,
            change_checks: None,
            usage,
            stale: Vec::new(),
            questions: Vec::new(),
            chat_stale: Vec::new(),
            world_version: None,
            assumptions: Vec::new(),
            steers: Vec::new(),
        };
        let root = task();
        let mut child = task();
        child.parent = Some(root.id);
        let mut grandchild = task();
        grandchild.parent = Some(child.id);
        let mut cancelled = task();
        cancelled.parent = Some(root.id);
        let mut ending = task();
        ending.parent = Some(root.id);
        let unrelated = task();
        let timing = HashMap::from([
            (
                root.id,
                TaskTiming {
                    queued: None,
                    attempts: vec![
                        attempt(AttemptOutcome::Retried, Some(calls(1))),
                        attempt(AttemptOutcome::Running, None),
                    ],
                },
            ),
            (
                child.id,
                TaskTiming {
                    queued: None,
                    attempts: vec![attempt(AttemptOutcome::Committed, Some(calls(2)))],
                },
            ),
            (
                grandchild.id,
                TaskTiming {
                    queued: None,
                    attempts: vec![attempt(AttemptOutcome::Running, None)],
                },
            ),
            (
                cancelled.id,
                TaskTiming {
                    queued: None,
                    attempts: vec![attempt(AttemptOutcome::Cancelled, None)],
                },
            ),
            (
                // An attempt whose usage is recorded while its tally is
                // still registered counts once, as recorded.
                ending.id,
                TaskTiming {
                    queued: None,
                    attempts: vec![attempt(AttemptOutcome::Running, Some(calls(5)))],
                },
            ),
            (
                unrelated.id,
                TaskTiming {
                    queued: None,
                    attempts: vec![attempt(AttemptOutcome::Committed, Some(calls(9)))],
                },
            ),
        ]);
        let live_usage = HashMap::from([
            (root.id, calls(3)),
            (grandchild.id, calls(4)),
            (cancelled.id, calls(7)),
            (ending.id, calls(50)),
            (unrelated.id, calls(90)),
        ]);
        let snapshot = RuntimeSnapshot {
            tasks: [&root, &child, &grandchild, &cancelled, &ending, &unrelated]
                .into_iter()
                .map(|task| (task.id, task.clone()))
                .collect(),
            running_agents: HashMap::new(),
            agent_mailbox_count: 0,
            queued_count: 0,
            running_count: 0,
            checks: HashMap::new(),
            committed: HashMap::new(),
            timing,
            live_usage,
            scores: HashMap::new(),
            waits: Vec::new(),
        };

        let spent = |task_id| {
            let mut calls: Vec<_> = snapshot
                .spent_under(task_id)
                .iter()
                .map(|usage| usage.model_calls)
                .collect();
            calls.sort_unstable();
            calls
        };
        assert_eq!(spent(root.id), [1, 2, 3, 4, 5]);
        assert_eq!(spent(child.id), [2, 4]);
        assert_eq!(spent(grandchild.id), [4]);
        assert!(spent(TaskId::new()).is_empty());
    }

    /// A base that serves fixed files to the overlays that read it; every
    /// other operation is refused.
    pub(super) struct FixedFiles(pub(super) HashMap<std::path::PathBuf, Vec<u8>>);

    fn refused() -> koteli_shared::error::RepoError {
        koteli_shared::error::RepoError::InvalidPath {
            path: std::path::PathBuf::new(),
            reason: "not supported by this fake".into(),
        }
    }

    #[async_trait]
    impl crate::repository::Repository for FixedFiles {
        async fn read_file(
            &self,
            path: &std::path::Path,
        ) -> Result<Vec<u8>, koteli_shared::error::RepoError> {
            self.0
                .get(path)
                .cloned()
                .ok_or_else(|| koteli_shared::error::RepoError::FileNotFound(path.to_path_buf()))
        }
        async fn write_file(
            &self,
            _: &std::path::Path,
            _: &[u8],
        ) -> Result<(), koteli_shared::error::RepoError> {
            Err(refused())
        }
        async fn snapshot(
            &self,
            _: &[std::path::PathBuf],
        ) -> Result<koteli_shared::event::RepoSnapshot, koteli_shared::error::RepoError> {
            Err(refused())
        }
        async fn propose_change(
            &self,
            _: koteli_shared::event::ChangeProposal,
        ) -> Result<(), koteli_shared::error::RepoError> {
            Err(refused())
        }
        async fn commit(
            &self,
            _: koteli_shared::id::ProposalId,
        ) -> Result<CommitId, koteli_shared::error::RepoError> {
            Err(refused())
        }
        async fn rollback(
            &self,
            _: koteli_shared::event::RepoSnapshot,
        ) -> Result<(), koteli_shared::error::RepoError> {
            Err(refused())
        }
        async fn exists(
            &self,
            path: &std::path::Path,
        ) -> Result<bool, koteli_shared::error::RepoError> {
            Ok(self.0.contains_key(path))
        }
        async fn glob(
            &self,
            _: &str,
        ) -> Result<Vec<std::path::PathBuf>, koteli_shared::error::RepoError> {
            Err(refused())
        }
        async fn diff(
            &self,
            _: &SnapshotId,
            _: &SnapshotId,
        ) -> Result<Vec<koteli_shared::event::FileChange>, koteli_shared::error::RepoError>
        {
            Err(refused())
        }
    }

    fn output(
        task_id: TaskId,
        agent_id: AgentId,
        changes: Vec<koteli_shared::event::FileChange>,
    ) -> AgentOutput {
        AgentOutput {
            task_id,
            agent_id,
            changes,
            reasoning: "done".into(),
            token_usage: 1,
            latency_ms: 1,
            model: "test".into(),
            snapshot_id: SnapshotId::new(),
            change_checks: None,
            reads: Vec::new(),
            bases: Default::default(),
            coordinated: false,
        }
    }

    /// Reads `path` through its overlay, says so, then waits: a stale-read
    /// notice ends it with no change, a shutdown cancels it.
    struct ReadingBehavior {
        task_id: TaskId,
        agent_id: AgentId,
        path: String,
        overlay: Arc<WorkspaceRepository>,
        read: mpsc::UnboundedSender<TaskId>,
        told: Arc<StdMutex<Vec<(TaskId, koteli_shared::event::StaleRead)>>>,
        told_chat: Arc<StdMutex<Vec<(TaskId, koteli_shared::event::ChatStaleRead)>>>,
    }

    #[async_trait]
    impl AgentBehavior for ReadingBehavior {
        async fn execute(
            &self,
            mailbox: &mut Mailbox,
            _bus: &EventBus,
        ) -> Result<AgentOutput, SystemError> {
            use crate::repository::Repository;
            self.overlay
                .read_file(std::path::Path::new(&self.path))
                .await
                .map_err(SystemError::Repository)?;
            let _ = self.read.send(self.task_id);
            let mut receiver = mailbox.receiver().expect("test mailbox receiver");
            loop {
                match receiver.recv().await {
                    Some(Message::StaleReads(stale)) => {
                        self.told.lock().unwrap().push((self.task_id, stale));
                        return Ok(output(self.task_id, self.agent_id, Vec::new()));
                    }
                    Some(Message::ChatStaleReads(stale)) => {
                        self.told_chat.lock().unwrap().push((self.task_id, stale));
                        return Ok(output(self.task_id, self.agent_id, Vec::new()));
                    }
                    Some(Message::Shutdown) | None => {
                        return Err(AgentError::SpawnFailed("cancelled by test".into()).into());
                    }
                    Some(_) => {}
                }
            }
        }

        fn read_log(&self) -> Option<Arc<WorkspaceRepository>> {
            Some(self.overlay.clone())
        }
    }

    /// A task described `read <path>` reads it and waits; `write <path>`
    /// at once proposes `new` as its content. `dependents` is its code
    /// graph.
    struct OverlapFactory {
        base: Arc<FixedFiles>,
        read: mpsc::UnboundedSender<TaskId>,
        told: Arc<StdMutex<Vec<(TaskId, koteli_shared::event::StaleRead)>>>,
        told_chat: Arc<StdMutex<Vec<(TaskId, koteli_shared::event::ChatStaleRead)>>>,
        dependents: Vec<koteli_shared::event::ReadDependency>,
    }

    struct WritingBehavior(AgentOutput);

    #[async_trait]
    impl AgentBehavior for WritingBehavior {
        async fn execute(&self, _: &mut Mailbox, _: &EventBus) -> Result<AgentOutput, SystemError> {
            Ok(self.0.clone())
        }
    }

    #[async_trait]
    impl BehaviorFactory for OverlapFactory {
        async fn create_behavior(
            &self,
            task: &Task,
            agent_id: AgentId,
        ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
            if let Some(path) = task.description.strip_prefix("read ") {
                return Ok(Box::new(ReadingBehavior {
                    task_id: task.id,
                    agent_id,
                    path: path.into(),
                    overlay: Arc::new(WorkspaceRepository::new(self.base.clone())),
                    read: self.read.clone(),
                    told: self.told.clone(),
                    told_chat: self.told_chat.clone(),
                }));
            }
            let path = task
                .description
                .strip_prefix("write ")
                .expect("read or write");
            Ok(Box::new(WritingBehavior(output(
                task.id,
                agent_id,
                vec![koteli_shared::event::FileChange {
                    path: path.into(),
                    old_hash: Some(crate::repository::content_hash(b"old")),
                    new_content: b"new".to_vec(),
                    change_type: koteli_shared::event::ChangeType::Modify,
                }],
            ))))
        }

        async fn file_dependents(
            &self,
            paths: &[String],
        ) -> Vec<koteli_shared::event::ReadDependency> {
            self.dependents
                .iter()
                .filter(|edge| paths.contains(&edge.depends_on))
                .cloned()
                .collect()
        }
    }

    #[tokio::test]
    async fn a_commit_tells_each_running_task_that_read_a_file_it_changed() {
        let event_bus = Arc::new(EventBus::new());
        let base = Arc::new(FixedFiles(
            [
                ("src/x.rs".into(), b"old".to_vec()),
                ("src/y.rs".into(), b"other".to_vec()),
            ]
            .into(),
        ));
        let (read_tx, mut read_rx) = mpsc::unbounded_channel();
        let told = Arc::new(StdMutex::new(Vec::new()));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(3))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(OverlapFactory {
                base,
                read: read_tx,
                told: told.clone(),
                dependents: Vec::new(),
                told_chat: Default::default(),
            }),
        );
        let runtime_api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let described = |description: &str| Task {
            description: description.into(),
            ..task()
        };
        let (reader, bystander, writer) = (
            described("read src/x.rs"),
            described("read src/y.rs"),
            described("write src/x.rs"),
        );
        let (reader_id, bystander_id, writer_id) = (reader.id, bystander.id, writer.id);

        runtime_api.submit_task(reader).await.unwrap();
        runtime_api.submit_task(bystander).await.unwrap();
        for _ in 0..2 {
            tokio::time::timeout(Duration::from_secs(2), read_rx.recv())
                .await
                .unwrap()
                .unwrap();
        }
        runtime_api.submit_task(writer).await.unwrap();
        wait_for_state(&runtime_api, writer_id, TaskState::Merged).await;
        wait_for_state(&runtime_api, reader_id, TaskState::Merged).await;

        let expected = koteli_shared::event::StaleRead {
            by_task: writer_id,
            paths: vec!["src/x.rs".into()],
            affected: Vec::new(),
        };
        assert_eq!(*told.lock().unwrap(), vec![(reader_id, expected.clone())]);
        let published = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::TaskStale {
                    task_id,
                    by_task,
                    paths,
                    ..
                }) = events.recv().await
                {
                    break (task_id, by_task, paths);
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(published, (reader_id, writer_id, expected.paths.clone()));
        let snapshot = runtime_api.snapshot().await.unwrap();
        let stale = |task_id| {
            snapshot
                .timing(task_id)
                .map(|timing| {
                    timing
                        .attempts
                        .iter()
                        .flat_map(|a| a.stale.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        assert_eq!(stale(reader_id), vec![expected]);
        assert!(stale(bystander_id).is_empty(), "it read only src/y.rs");
        assert!(stale(writer_id).is_empty());
        assert_eq!(
            snapshot.task(bystander_id).map(|task| task.state),
            Some(TaskState::Running)
        );

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    /// I-012: a staged change reached no file, so the task merges without a
    /// commit announcement or a stale-read notice to a task that read it.
    #[tokio::test]
    async fn a_staged_change_merges_without_a_commit_or_a_stale_read_notice() {
        let event_bus = Arc::new(EventBus::new());
        let base = Arc::new(FixedFiles([("src/x.rs".into(), b"old".to_vec())].into()));
        let (read_tx, mut read_rx) = mpsc::unbounded_channel();
        let told = Arc::new(StdMutex::new(Vec::new()));
        let staged = ValidationResult::passed(crate::staging::STAGED_CHECK, false);
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(2))),
            Arc::new(ScriptedWorkflow::with_results(vec![Ok(
                WorkflowResult::Staged {
                    checks: vec![staged.clone()],
                },
            )])),
            Arc::new(OverlapFactory {
                base,
                read: read_tx,
                told: told.clone(),
                dependents: Vec::new(),
                told_chat: Default::default(),
            }),
        );
        let runtime_api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let reader = Task {
            description: "read src/x.rs".into(),
            ..task()
        };
        let writer = Task {
            description: "write src/x.rs".into(),
            ..task()
        };
        let (reader_id, writer_id) = (reader.id, writer.id);

        runtime_api.submit_task(reader).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), read_rx.recv())
            .await
            .unwrap()
            .unwrap();
        runtime_api.submit_task(writer).await.unwrap();
        wait_for_state(&runtime_api, writer_id, TaskState::Merged).await;

        let snapshot = runtime_api.snapshot().await.unwrap();
        assert_eq!(snapshot.checks(writer_id), &[staged][..]);
        assert_eq!(
            snapshot.task(reader_id).map(|task| task.state),
            Some(TaskState::Running),
            "the reader was not told anything changed"
        );
        assert!(told.lock().unwrap().is_empty());
        let mut completed = false;
        while let Ok(Ok(event)) =
            tokio::time::timeout(Duration::from_millis(100), events.recv()).await
        {
            match event {
                Event::CommitAccepted { .. } => panic!("a staged change announced a commit"),
                Event::TaskStale { .. } => panic!("a staged change sent a stale-read notice"),
                Event::TaskCompleted(id, Ok(())) if id == writer_id => completed = true,
                _ => {}
            }
        }
        assert!(completed, "the staged task completed");

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn a_chat_turn_commit_tells_each_running_task_that_read_a_file_it_changed() {
        let event_bus = Arc::new(EventBus::new());
        let base = Arc::new(FixedFiles(
            [
                ("src/x.rs".into(), b"old".to_vec()),
                ("src/y.rs".into(), b"other".to_vec()),
            ]
            .into(),
        ));
        let (read_tx, mut read_rx) = mpsc::unbounded_channel();
        let told = Arc::new(StdMutex::new(Vec::new()));
        let told_chat = Arc::new(StdMutex::new(Vec::new()));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(3))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(OverlapFactory {
                base,
                read: read_tx,
                told: told.clone(),
                told_chat: told_chat.clone(),
                dependents: Vec::new(),
            }),
        );
        let runtime_api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let described = |description: &str| Task {
            description: description.into(),
            ..task()
        };
        let (reader, bystander) = (described("read src/x.rs"), described("read src/y.rs"));
        let (reader_id, bystander_id) = (reader.id, bystander.id);
        runtime_api.submit_task(reader).await.unwrap();
        runtime_api.submit_task(bystander).await.unwrap();
        for _ in 0..2 {
            tokio::time::timeout(Duration::from_secs(2), read_rx.recv())
                .await
                .unwrap()
                .unwrap();
        }

        let listener: &dyn crate::snapshot_pins::CommitListener = &runtime_api;
        listener
            .chat_committed(
                "chat-1".into(),
                vec![
                    crate::snapshot_pins::CommittedFile {
                        path: "src/x.rs".into(),
                        hash: Some(crate::repository::content_hash(b"new")),
                    },
                    // What the bystander read, committed unchanged: not stale.
                    crate::snapshot_pins::CommittedFile {
                        path: "src/y.rs".into(),
                        hash: Some(crate::repository::content_hash(b"other")),
                    },
                ],
            )
            .await;
        wait_for_state(&runtime_api, reader_id, TaskState::Merged).await;

        let expected = koteli_shared::event::ChatStaleRead {
            by_session: "chat-1".into(),
            paths: vec!["src/x.rs".into()],
            affected: Vec::new(),
        };
        assert_eq!(
            *told_chat.lock().unwrap(),
            vec![(reader_id, expected.clone())]
        );
        assert!(told.lock().unwrap().is_empty(), "no task committed");
        let published = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::TaskStaleByChat {
                    task_id,
                    by_session,
                    paths,
                    ..
                }) = events.recv().await
                {
                    break (task_id, by_session, paths);
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            published,
            (reader_id, "chat-1".to_string(), expected.paths.clone())
        );
        let snapshot = runtime_api.snapshot().await.unwrap();
        let chat_stale = |task_id| {
            snapshot
                .timing(task_id)
                .map(|timing| {
                    timing
                        .attempts
                        .iter()
                        .flat_map(|a| a.chat_stale.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        assert_eq!(chat_stale(reader_id), vec![expected]);
        assert!(chat_stale(bystander_id).is_empty(), "src/y.rs is unchanged");
        assert_eq!(
            snapshot.task(bystander_id).map(|task| task.state),
            Some(TaskState::Running)
        );

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn a_commit_tells_each_running_task_that_read_a_file_depending_on_it() {
        let event_bus = Arc::new(EventBus::new());
        let base = Arc::new(FixedFiles(
            [
                ("src/x.rs".into(), b"old".to_vec()),
                ("src/y.rs".into(), b"use crate::x;".to_vec()),
                ("src/z.rs".into(), b"other".to_vec()),
            ]
            .into(),
        ));
        let edge = koteli_shared::event::ReadDependency {
            path: "src/y.rs".into(),
            depends_on: "src/x.rs".into(),
            line: 1,
            via: None,
        };
        let (read_tx, mut read_rx) = mpsc::unbounded_channel();
        let told = Arc::new(StdMutex::new(Vec::new()));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(3))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(OverlapFactory {
                base,
                read: read_tx,
                told: told.clone(),
                dependents: vec![edge.clone()],
                told_chat: Default::default(),
            }),
        );
        let runtime_api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let described = |description: &str| Task {
            description: description.into(),
            ..task()
        };
        let (dependent, bystander, writer) = (
            described("read src/y.rs"),
            described("read src/z.rs"),
            described("write src/x.rs"),
        );
        let (dependent_id, bystander_id, writer_id) = (dependent.id, bystander.id, writer.id);

        runtime_api.submit_task(dependent).await.unwrap();
        runtime_api.submit_task(bystander).await.unwrap();
        for _ in 0..2 {
            tokio::time::timeout(Duration::from_secs(2), read_rx.recv())
                .await
                .unwrap()
                .unwrap();
        }
        runtime_api.submit_task(writer).await.unwrap();
        wait_for_state(&runtime_api, writer_id, TaskState::Merged).await;
        wait_for_state(&runtime_api, dependent_id, TaskState::Merged).await;

        let expected = koteli_shared::event::StaleRead {
            by_task: writer_id,
            paths: Vec::new(),
            affected: vec![edge],
        };
        assert_eq!(
            *told.lock().unwrap(),
            vec![(dependent_id, expected.clone())]
        );
        let published = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::TaskStale {
                    task_id,
                    paths,
                    affected,
                    ..
                }) = events.recv().await
                {
                    break (task_id, paths, affected);
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            published,
            (dependent_id, Vec::new(), expected.affected.clone())
        );
        let snapshot = runtime_api.snapshot().await.unwrap();
        let stale = |task_id| {
            snapshot
                .timing(task_id)
                .map(|timing| {
                    timing
                        .attempts
                        .iter()
                        .flat_map(|a| a.stale.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        assert_eq!(stale(dependent_id), vec![expected]);
        assert!(stale(bystander_id).is_empty(), "z.rs does not use x.rs");

        stop_runtime(&runtime_api, runtime_handle).await;
    }

    #[tokio::test]
    async fn a_commit_tells_a_running_task_about_a_chain_and_its_attempt_keeps_the_middle_file() {
        let event_bus = Arc::new(EventBus::new());
        let base = Arc::new(FixedFiles(
            [
                ("src/x.rs".into(), b"old".to_vec()),
                ("src/y.rs".into(), b"use crate::x;".to_vec()),
                ("src/w.rs".into(), b"use crate::y;".to_vec()),
            ]
            .into(),
        ));
        let chain = koteli_shared::event::ReadDependency {
            path: "src/w.rs".into(),
            depends_on: "src/x.rs".into(),
            line: 1,
            via: Some("src/y.rs".into()),
        };
        let (read_tx, mut read_rx) = mpsc::unbounded_channel();
        let told = Arc::new(StdMutex::new(Vec::new()));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            Arc::new(RwLock::new(Scheduler::new(3))),
            Arc::new(ScriptedWorkflow::committed()),
            Arc::new(OverlapFactory {
                base,
                read: read_tx,
                told: told.clone(),
                dependents: vec![chain.clone()],
                told_chat: Default::default(),
            }),
        );
        let runtime_api = runtime.handle();
        let mut events = event_bus.subscribe(crate::event::EventFilter::All);
        let runtime_handle = tokio::spawn(async move { runtime.run().await });
        let described = |description: &str| Task {
            description: description.into(),
            ..task()
        };
        let (far, writer) = (described("read src/w.rs"), described("write src/x.rs"));
        let (far_id, writer_id) = (far.id, writer.id);

        runtime_api.submit_task(far).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), read_rx.recv())
            .await
            .unwrap()
            .unwrap();
        runtime_api.submit_task(writer).await.unwrap();
        wait_for_state(&runtime_api, writer_id, TaskState::Merged).await;
        wait_for_state(&runtime_api, far_id, TaskState::Merged).await;

        let expected = koteli_shared::event::StaleRead {
            by_task: writer_id,
            paths: Vec::new(),
            affected: vec![chain],
        };
        assert_eq!(*told.lock().unwrap(), vec![(far_id, expected.clone())]);
        let published = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(Event::TaskStale { affected, .. }) = events.recv().await {
                    break affected;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(published, expected.affected);
        let snapshot = runtime_api.snapshot().await.unwrap();
        let recorded: Vec<_> = snapshot
            .timing(far_id)
            .map(|timing| {
                timing
                    .attempts
                    .iter()
                    .flat_map(|a| a.stale.clone())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(recorded, vec![expected], "the attempt keeps via");

        stop_runtime(&runtime_api, runtime_handle).await;
    }
}
