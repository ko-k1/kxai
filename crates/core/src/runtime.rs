use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use kxai_shared::error::{AgentError, SystemError, TaskError};
use kxai_shared::event::Event;
use kxai_shared::id::{AgentId, CommitId, TaskId};
use kxai_shared::message::Message;
use kxai_shared::task::{Task, TaskState};
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{error, info, warn};

use crate::agent::{Agent, AgentOutput, AgentRole, BehaviorFactory};
use crate::event::EventBus;
use crate::scheduler::{Scheduler, SchedulerError};
use crate::task::TaskStateMachine;
use crate::workflow::{WorkflowDriver, WorkflowResult};

const RUNTIME_CHANNEL_CAPACITY: usize = 256;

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
    #[error("child task {0} cannot declare dependencies")]
    ChildTaskHasDependencies(TaskId),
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
}

impl RuntimeSnapshot {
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
    Shutdown {
        reply: Option<oneshot::Sender<()>>,
    },
}

enum RuntimeOutcome {
    AgentCompleted(AgentOutput),
    AgentFailed {
        task_id: TaskId,
        agent_id: AgentId,
        error: SystemError,
    },
    WorkflowFinished {
        task_id: TaskId,
        agent_id: AgentId,
        result: Result<WorkflowResult, SystemError>,
    },
}

impl RuntimeOutcome {
    fn task_id(&self) -> TaskId {
        match self {
            Self::AgentCompleted(output) => output.task_id,
            Self::AgentFailed { task_id, .. } | Self::WorkflowFinished { task_id, .. } => *task_id,
        }
    }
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
    retry_counts: Arc<RwLock<HashMap<TaskId, u8>>>,
    agent_mailboxes: Arc<RwLock<HashMap<AgentId, mpsc::Sender<Message>>>>,
    task_started_at: HashMap<TaskId, Instant>,
    committing_tasks: HashSet<TaskId>,
    agent_tasks: JoinSet<()>,
    workflow_tasks: JoinSet<()>,
}

impl Runtime {
    pub fn new(
        event_bus: Arc<EventBus>,
        scheduler: Arc<RwLock<Scheduler>>,
        workflow_driver: Arc<dyn WorkflowDriver>,
        behavior_factory: Arc<dyn BehaviorFactory>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(RUNTIME_CHANNEL_CAPACITY);
        let (outcome_tx, outcome_rx) = mpsc::channel(RUNTIME_CHANNEL_CAPACITY);
        Self {
            event_bus,
            scheduler,
            workflow_driver,
            behavior_factory,
            cmd_tx,
            cmd_rx,
            outcome_tx,
            outcome_rx,
            tasks: Arc::new(RwLock::new(HashMap::new())),
            running_agents: Arc::new(RwLock::new(HashMap::new())),
            retry_counts: Arc::new(RwLock::new(HashMap::new())),
            agent_mailboxes: Arc::new(RwLock::new(HashMap::new())),
            task_started_at: HashMap::new(),
            committing_tasks: HashSet::new(),
            agent_tasks: JoinSet::new(),
            workflow_tasks: JoinSet::new(),
        }
    }

    pub fn handle(&self) -> RuntimeHandle {
        RuntimeHandle {
            cmd_tx: self.cmd_tx.clone(),
        }
    }

    pub fn event_bus(&self) -> &Arc<EventBus> {
        &self.event_bus
    }

    pub async fn run(&mut self) {
        info!("kxai runtime starting");

        loop {
            tokio::select! {
                command = self.cmd_rx.recv() => {
                    match command {
                        Some(RuntimeCommand::SubmitTask {
                            task,
                            yielding_agent,
                            reply,
                        }) => {
                            let _ = reply.send(
                                self.handle_submit_task(*task, yielding_agent).await
                            );
                        }
                        Some(RuntimeCommand::CancelTask { task_id, reply }) => {
                            info!(task = %task_id, "cancelling task");
                            let result = self.handle_cancel_task(task_id).await;
                            if let Some(reply) = reply {
                                let _ = reply.send(result);
                            } else if let Err(error) = result {
                                warn!(task = %task_id, "internal cancellation failed: {error}");
                            }
                        }
                        Some(RuntimeCommand::Snapshot { reply }) => {
                            let _ = reply.send(self.runtime_snapshot().await);
                        }
                        Some(RuntimeCommand::SendToAgent {
                            agent_id,
                            message,
                            reply,
                        }) => {
                            let _ =
                                reply.send(self.deliver_agent_message(agent_id, *message).await);
                        }
                        Some(RuntimeCommand::Shutdown { reply }) => {
                            info!("kxai runtime shutting down");
                            self.shutdown_runtime().await;
                            if let Some(reply) = reply {
                                let _ = reply.send(());
                            }
                            break;
                        }
                        None => {
                            info!("kxai runtime command channel closed");
                            self.shutdown_runtime().await;
                            break;
                        }
                    }
                }
                outcome = self.outcome_rx.recv() => {
                    if let Some(outcome) = outcome {
                        self.handle_outcome(outcome).await;
                    }
                }
                result = self.agent_tasks.join_next(), if !self.agent_tasks.is_empty() => {
                    if let Some(Err(error)) = result {
                        warn!("agent task join failed: {error}");
                    }
                }
                result = self.workflow_tasks.join_next(), if !self.workflow_tasks.is_empty() => {
                    if let Some(Err(error)) = result {
                        warn!("workflow task join failed: {error}");
                    }
                }
            }
        }
    }

    async fn runtime_snapshot(&self) -> RuntimeSnapshot {
        let tasks = self.tasks.read().await.clone();
        let running_agents = self.running_agents.read().await.clone();
        let agent_mailbox_count = self.agent_mailboxes.read().await.len();
        let scheduler = self.scheduler.read().await;
        RuntimeSnapshot {
            tasks,
            running_agents,
            agent_mailbox_count,
            queued_count: scheduler.queued_count(),
            running_count: scheduler.running_count(),
        }
    }

    async fn deliver_agent_message(
        &self,
        agent_id: AgentId,
        message: Message,
    ) -> Result<(), RuntimeError> {
        let sender = self
            .agent_mailboxes
            .read()
            .await
            .get(&agent_id)
            .cloned()
            .ok_or(RuntimeError::AgentNotFound(agent_id))?;
        sender.try_send(message).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => RuntimeError::AgentMailboxFull(agent_id),
            mpsc::error::TrySendError::Closed(_) => RuntimeError::AgentMailboxClosed(agent_id),
        })
    }

    async fn signal_agent_shutdown(&self) {
        let mailboxes: Vec<_> = self
            .agent_mailboxes
            .read()
            .await
            .iter()
            .map(|(agent_id, sender)| (*agent_id, sender.clone()))
            .collect();
        for (agent_id, sender) in mailboxes {
            if let Err(error) = sender.try_send(Message::Shutdown) {
                warn!(agent = %agent_id, "failed to deliver runtime shutdown: {error}");
            }
        }
    }

    async fn shutdown_runtime(&mut self) {
        self.signal_agent_shutdown().await;

        let graceful_agents = async {
            while let Some(result) = self.agent_tasks.join_next().await {
                if let Err(error) = result {
                    warn!("agent task join failed during shutdown: {error}");
                }
            }
        };
        if tokio::time::timeout(Duration::from_millis(250), graceful_agents)
            .await
            .is_err()
        {
            self.agent_tasks.shutdown().await;
        }
        self.workflow_tasks.shutdown().await;

        let cancellable: Vec<_> = self
            .tasks
            .read()
            .await
            .values()
            .filter(|task| task.state.can_transition_to(TaskState::Cancelled))
            .map(|task| task.id)
            .collect();
        for task_id in cancellable {
            if let Err(error) = self.transition_task(task_id, TaskState::Cancelled).await {
                error!(task = %task_id, "failed to cancel task during shutdown: {error}");
                continue;
            }
            self.scheduler.write().await.cancel_task(task_id);
            self.publish_event(
                Event::TaskFailed(task_id, SystemError::Task(TaskError::Cancelled { task_id })),
                None,
                None,
            )
            .await;
        }

        self.running_agents.write().await.clear();
        self.agent_mailboxes.write().await.clear();
        self.retry_counts.write().await.clear();
        self.task_started_at.clear();
        self.committing_tasks.clear();
    }

    async fn handle_submit_task(
        &mut self,
        mut task: Task,
        yielding_agent: Option<AgentId>,
    ) -> Result<TaskId, RuntimeError> {
        let task_id = task.id;
        info!(task = %task_id, kind = %task.kind, "submitting task");

        if task.state != TaskState::Pending {
            let error = RuntimeError::InvalidSubmissionState {
                task_id,
                state: task.state,
            };
            self.publish_submission_failure(task_id, error.to_string())
                .await;
            return Err(error);
        }

        let yielding_task = if let Some(parent_agent) = yielding_agent {
            if task.owner != Some(parent_agent) {
                let error = RuntimeError::InvalidChildOwner {
                    task_id,
                    expected: parent_agent,
                    actual: task.owner,
                };
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            }
            if !task.dependencies.is_empty() {
                let error = RuntimeError::ChildTaskHasDependencies(task_id);
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            }
            let Some(parent_task) = self.running_agents.read().await.get(&parent_agent).copied()
            else {
                let error = RuntimeError::AgentNotFound(parent_agent);
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            };
            Some(parent_task)
        } else {
            None
        };

        let ready = {
            let mut scheduler = self.scheduler.write().await;
            if let Err(error) = scheduler.register_task(&task) {
                drop(scheduler);
                let error = RuntimeError::Scheduler(error);
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            }
            scheduler.dependencies_satisfied(task_id)
        };
        self.task_started_at.insert(task_id, Instant::now());

        let failed_dependency = self.failed_dependency(&task).await;
        if let Some((dependency, reason)) = failed_dependency {
            if let Err(error) = TaskStateMachine::transition(&mut task, TaskState::Cancelled) {
                self.scheduler.write().await.unregister_task(task_id);
                let error = RuntimeError::Invariant(format!(
                    "failed to cancel dependency-blocked task {task_id}: {error}"
                ));
                self.task_started_at.remove(&task_id);
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            }
            self.tasks.write().await.insert(task_id, task);
            self.publish_event(Event::TaskCreated(task_id), None, None)
                .await;
            self.publish_event(Event::TaskBlocked(task_id, vec![dependency]), None, None)
                .await;
            self.publish_event(
                Event::TaskFailed(
                    task_id,
                    SystemError::Task(TaskError::DependencyFailed {
                        task_id: dependency,
                        reason,
                    }),
                ),
                None,
                None,
            )
            .await;
            self.task_started_at.remove(&task_id);
            return Ok(task_id);
        }

        if ready {
            if let Err(error) = TaskStateMachine::transition(&mut task, TaskState::Queued) {
                self.scheduler.write().await.unregister_task(task_id);
                let error = RuntimeError::Invariant(format!(
                    "failed to queue submitted task {task_id}: {error}"
                ));
                self.task_started_at.remove(&task_id);
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            }
            let queue_result = self.scheduler.write().await.queue_registered(task.clone());
            if let Err(error) = queue_result {
                let mut scheduler = self.scheduler.write().await;
                scheduler.unregister_task(task_id);
                drop(scheduler);
                let error = RuntimeError::Scheduler(error);
                self.task_started_at.remove(&task_id);
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            }
        }

        if let Some(parent_task) = yielding_task
            && !self
                .scheduler
                .write()
                .await
                .yield_task_capacity(parent_task)
        {
            self.scheduler.write().await.unregister_task(task_id);
            self.task_started_at.remove(&task_id);
            let error = RuntimeError::Invariant(format!(
                "parent task {parent_task} is not running while submitting child {task_id}"
            ));
            self.publish_submission_failure(task_id, error.to_string())
                .await;
            return Err(error);
        }

        let dependencies = task.dependencies.clone();
        self.tasks.write().await.insert(task_id, task);
        self.publish_event(Event::TaskCreated(task_id), None, None)
            .await;
        if !ready {
            self.publish_event(Event::TaskBlocked(task_id, dependencies), None, None)
                .await;
        }
        self.dispatch_pending().await;
        Ok(task_id)
    }

    async fn failed_dependency(&self, task: &Task) -> Option<(TaskId, String)> {
        let tasks = self.tasks.read().await;
        task.dependencies.iter().find_map(|dependency| {
            let state = tasks.get(dependency)?.state;
            matches!(
                state,
                TaskState::Failed | TaskState::RetryExhausted | TaskState::Cancelled
            )
            .then(|| {
                (
                    *dependency,
                    format!("dependency is in terminal state {state:?}"),
                )
            })
        })
    }

    async fn publish_submission_failure(&self, task_id: TaskId, reason: String) {
        warn!(task = %task_id, "task submission rejected: {reason}");
        self.publish_event(
            Event::TaskFailed(
                task_id,
                SystemError::Internal(format!("task submission rejected: {reason}")),
            ),
            None,
            None,
        )
        .await;
    }

    async fn handle_cancel_task(&mut self, task_id: TaskId) -> Result<(), RuntimeError> {
        if self.committing_tasks.contains(&task_id) {
            warn!(
                task = %task_id,
                "cancellation arrived after the workflow commit boundary"
            );
            return Err(RuntimeError::CommitInProgress(task_id));
        }

        let state = self.tasks.read().await.get(&task_id).map(|task| task.state);
        let Some(state) = state else {
            warn!(task = %task_id, "cannot cancel unknown task");
            return Err(RuntimeError::TaskNotFound(task_id));
        };
        if state.is_terminal() {
            warn!(task = %task_id, ?state, "task is already terminal");
            return Err(RuntimeError::TaskAlreadyTerminal { task_id, state });
        }
        if let Err(error) = self.transition_task(task_id, TaskState::Cancelled).await {
            let runtime_error = RuntimeError::Invariant(error.to_string());
            self.handle_invariant_failure(task_id, error).await;
            return Err(runtime_error);
        }

        let agents = self.remove_agents_for_task(task_id).await;
        Self::signal_shutdown_to(&agents);
        self.cancel_coordinator_children(&agents).await;
        self.retry_counts.write().await.remove(&task_id);
        self.task_started_at.remove(&task_id);
        self.scheduler.write().await.cancel_task(task_id);

        self.publish_event(
            Event::TaskFailed(task_id, SystemError::Task(TaskError::Cancelled { task_id })),
            None,
            None,
        )
        .await;
        self.cancel_dependents(task_id, "dependency was cancelled")
            .await;
        self.dispatch_pending().await;
        Ok(())
    }

    async fn cancel_coordinator_children(&self, agents: &[(AgentId, mpsc::Sender<Message>)]) {
        let agent_ids: HashSet<_> = agents.iter().map(|(agent_id, _)| *agent_id).collect();
        let child_task_ids: Vec<_> = self
            .tasks
            .read()
            .await
            .values()
            .filter(|task| {
                task.owner.is_some_and(|owner| agent_ids.contains(&owner))
                    && !task.state.is_terminal()
            })
            .map(|task| task.id)
            .collect();
        for child_task_id in child_task_ids {
            if let Err(error) = self
                .cmd_tx
                .send(RuntimeCommand::CancelTask {
                    task_id: child_task_id,
                    reply: None,
                })
                .await
            {
                warn!(task = %child_task_id, "failed to queue child cancellation: {error}");
            }
        }
    }

    fn signal_shutdown_to(agents: &[(AgentId, mpsc::Sender<Message>)]) {
        for (agent_id, sender) in agents {
            if let Err(error) = sender.try_send(Message::Shutdown) {
                warn!(agent = %agent_id, "failed to deliver task shutdown: {error}");
            }
        }
    }

    async fn handle_outcome(&mut self, outcome: RuntimeOutcome) {
        let task_id = outcome.task_id();
        let result = match outcome {
            RuntimeOutcome::AgentCompleted(output) => self.handle_agent_completed(output).await,
            RuntimeOutcome::AgentFailed {
                task_id,
                agent_id,
                error,
            } => {
                if self.task_state(task_id).await == Some(TaskState::Cancelled) {
                    self.remove_agents_for_task(task_id).await;
                    Ok(())
                } else {
                    self.handle_task_failure(task_id, Some(agent_id), error)
                        .await
                }
            }
            RuntimeOutcome::WorkflowFinished {
                task_id,
                agent_id,
                result,
            } => {
                self.committing_tasks.remove(&task_id);
                match result {
                    Ok(WorkflowResult::Committed(commit_id)) => {
                        self.handle_committed(task_id, agent_id, commit_id).await
                    }
                    Ok(WorkflowResult::ValidationFailed { results, is_fatal }) => {
                        let reasons = results
                            .iter()
                            .filter(|result| result.is_failed())
                            .map(|result| {
                                format!(
                                    "{}: {}",
                                    result.check_name,
                                    result.message.as_deref().unwrap_or("failed")
                                )
                            })
                            .collect();
                        self.handle_task_failure(
                            task_id,
                            Some(agent_id),
                            SystemError::Task(TaskError::ValidationFailed { reasons, is_fatal }),
                        )
                        .await
                    }
                    Err(error) => {
                        self.handle_task_failure(task_id, Some(agent_id), error)
                            .await
                    }
                }
            }
        };

        if let Err(error) = result {
            self.handle_invariant_failure(task_id, error).await;
        }
        self.dispatch_pending().await;
    }

    async fn handle_agent_completed(&mut self, output: AgentOutput) -> Result<(), SystemError> {
        let task_id = output.task_id;
        let agent_id = output.agent_id;
        let registered_task = self.running_agents.read().await.get(&agent_id).copied();
        if registered_task != Some(task_id) {
            return Err(SystemError::Internal(format!(
                "agent {agent_id} completed task {task_id}, but registry contains {registered_task:?}"
            )));
        }

        match self.task_state(task_id).await {
            Some(TaskState::Cancelled) => {
                self.remove_agents_for_task(task_id).await;
                return Ok(());
            }
            Some(TaskState::Running) => {}
            Some(state) => {
                return Err(SystemError::Internal(format!(
                    "agent completed task {task_id} from unexpected state {state:?}"
                )));
            }
            None => {
                return Err(SystemError::Internal(format!(
                    "task {task_id} disappeared before agent completion"
                )));
            }
        }

        if !self.committing_tasks.insert(task_id) {
            return Err(SystemError::Internal(format!(
                "task {task_id} entered workflow more than once"
            )));
        }

        self.publish_event(
            Event::AIThinkCompleted {
                agent_id,
                task_id,
                token_usage: output.token_usage,
                latency_ms: output.latency_ms,
                model: output.model.clone(),
            },
            Some(agent_id),
            Some(output.reasoning.clone()),
        )
        .await;
        self.publish_event(
            Event::AgentNodeOutput {
                id: agent_id,
                task_id,
                summary: truncate_chars(&output.reasoning, 200),
            },
            Some(agent_id),
            None,
        )
        .await;

        let task = self
            .tasks
            .read()
            .await
            .get(&task_id)
            .cloned()
            .ok_or_else(|| {
                SystemError::Internal(format!("task {task_id} missing at workflow boundary"))
            })?;
        let remaining = self.remaining_task_time(&task);
        let workflow_driver = self.workflow_driver.clone();
        let outcome_tx = self.outcome_tx.clone();
        self.workflow_tasks.spawn(async move {
            let workflow = workflow_driver.complete_task(
                &task,
                agent_id,
                output.snapshot_id,
                output.changes,
                output.reasoning,
            );
            let result = match tokio::time::timeout(remaining, workflow).await {
                Ok(result) => result,
                Err(_) => Err(SystemError::Task(TaskError::Timeout(remaining))),
            };
            if outcome_tx
                .send(RuntimeOutcome::WorkflowFinished {
                    task_id,
                    agent_id,
                    result,
                })
                .await
                .is_err()
            {
                warn!(task = %task_id, "runtime stopped before workflow outcome delivery");
            }
        });
        Ok(())
    }

    async fn handle_committed(
        &mut self,
        task_id: TaskId,
        agent_id: AgentId,
        commit_id: CommitId,
    ) -> Result<(), SystemError> {
        self.transition_task(task_id, TaskState::Passed).await?;
        self.transition_task(task_id, TaskState::Merged).await?;
        self.scheduler.write().await.complete_task(task_id);
        self.retry_counts.write().await.remove(&task_id);
        self.task_started_at.remove(&task_id);
        self.remove_agents_for_task(task_id).await;

        self.publish_event(
            Event::CommitAccepted {
                id: commit_id,
                agent: agent_id,
            },
            Some(agent_id),
            None,
        )
        .await;
        self.publish_event(Event::TaskCompleted(task_id, Ok(())), Some(agent_id), None)
            .await;
        self.release_dependents(task_id).await
    }

    async fn handle_task_failure(
        &mut self,
        task_id: TaskId,
        agent_id: Option<AgentId>,
        failure: SystemError,
    ) -> Result<(), SystemError> {
        if self.task_state(task_id).await == Some(TaskState::Cancelled) {
            self.remove_agents_for_task(task_id).await;
            return Ok(());
        }

        let should_retry = matches!(
            &failure,
            SystemError::Task(TaskError::ValidationFailed {
                is_fatal: false,
                ..
            })
        );
        if should_retry {
            let attempt = self
                .retry_counts
                .read()
                .await
                .get(&task_id)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            let max_retries = self
                .tasks
                .read()
                .await
                .get(&task_id)
                .map(|task| task.budget.max_retries)
                .ok_or_else(|| {
                    SystemError::Internal(format!("task {task_id} missing while handling retry"))
                })?;

            if attempt > max_retries {
                warn!(
                    task = %task_id,
                    attempts = attempt,
                    retries = max_retries,
                    "task retry budget exhausted"
                );
                self.transition_task(task_id, TaskState::Retry).await?;
                self.transition_task(task_id, TaskState::RetryExhausted)
                    .await?;
                self.retry_counts.write().await.remove(&task_id);
                self.task_started_at.remove(&task_id);
                self.scheduler.write().await.fail_task(task_id);
                self.remove_agents_for_task(task_id).await;
                let terminal_error = SystemError::Task(TaskError::RetryExhausted {
                    attempts: attempt,
                    last_error: Box::new(failure),
                });
                self.publish_event(Event::TaskFailed(task_id, terminal_error), agent_id, None)
                    .await;
                self.cancel_dependents(task_id, "dependency exhausted its retry budget")
                    .await;
                return Ok(());
            }

            info!(
                task = %task_id,
                attempt,
                retries = max_retries,
                "retrying task after validation failure"
            );
            self.retry_counts.write().await.insert(task_id, attempt);
            let queued_task = {
                let mut tasks = self.tasks.write().await;
                let task = tasks.get_mut(&task_id).ok_or_else(|| {
                    SystemError::Internal(format!("task {task_id} missing while preparing retry"))
                })?;
                if let SystemError::Task(TaskError::ValidationFailed { reasons, .. }) = &failure
                    && !reasons.is_empty()
                {
                    task.retry_feedback.push(format!(
                        "Your previous attempt failed validation:\n- {}\nFix the code and try again.",
                        reasons.join("\n- ")
                    ));
                }
                TaskStateMachine::transition(task, TaskState::Retry).map_err(SystemError::Task)?;
                TaskStateMachine::transition(task, TaskState::Queued).map_err(SystemError::Task)?;
                task.clone()
            };
            self.remove_agents_for_task(task_id).await;
            let mut scheduler = self.scheduler.write().await;
            scheduler.retry_task(task_id);
            scheduler
                .queue_registered(queued_task)
                .map_err(scheduler_system_error)?;
            return Ok(());
        }

        warn!(task = %task_id, error = %failure, "task failed");
        self.transition_task(task_id, TaskState::Failed).await?;
        self.retry_counts.write().await.remove(&task_id);
        self.task_started_at.remove(&task_id);
        self.scheduler.write().await.fail_task(task_id);
        self.remove_agents_for_task(task_id).await;
        self.publish_event(Event::TaskFailed(task_id, failure), agent_id, None)
            .await;
        self.cancel_dependents(task_id, "dependency failed").await;
        Ok(())
    }

    async fn release_dependents(&mut self, completed_task: TaskId) -> Result<(), SystemError> {
        let mut tasks = self.tasks.write().await;
        let mut scheduler = self.scheduler.write().await;
        for dependent_id in scheduler.dependents_of(completed_task) {
            if !scheduler.dependencies_satisfied(dependent_id) {
                continue;
            }
            let Some(task) = tasks.get_mut(&dependent_id) else {
                return Err(SystemError::Internal(format!(
                    "scheduler contains dependent task {dependent_id}, but runtime does not"
                )));
            };
            if task.state != TaskState::Pending {
                continue;
            }
            TaskStateMachine::transition(task, TaskState::Queued).map_err(SystemError::Task)?;
            scheduler
                .queue_registered(task.clone())
                .map_err(scheduler_system_error)?;
        }
        Ok(())
    }

    async fn cancel_dependents(&mut self, failed_task: TaskId, reason: &str) {
        let dependent_ids = {
            let scheduler = self.scheduler.read().await;
            let mut queue = VecDeque::from(scheduler.dependents_of(failed_task));
            let mut seen = HashSet::new();
            while let Some(task_id) = queue.pop_front() {
                if seen.insert(task_id) {
                    queue.extend(scheduler.dependents_of(task_id));
                }
            }
            seen.into_iter().collect::<Vec<_>>()
        };

        for dependent_id in dependent_ids {
            let state = self.task_state(dependent_id).await;
            if state.is_none_or(|state| state.is_terminal()) {
                continue;
            }
            if let Err(error) = self
                .transition_task(dependent_id, TaskState::Cancelled)
                .await
            {
                error!(
                    task = %dependent_id,
                    dependency = %failed_task,
                    "failed to cancel dependent task: {error}"
                );
                continue;
            }
            self.committing_tasks.remove(&dependent_id);
            self.scheduler.write().await.cancel_task(dependent_id);
            self.retry_counts.write().await.remove(&dependent_id);
            self.task_started_at.remove(&dependent_id);
            let agents = self.remove_agents_for_task(dependent_id).await;
            Self::signal_shutdown_to(&agents);
            self.publish_event(
                Event::TaskBlocked(dependent_id, vec![failed_task]),
                None,
                None,
            )
            .await;
            self.publish_event(
                Event::TaskFailed(
                    dependent_id,
                    SystemError::Task(TaskError::DependencyFailed {
                        task_id: failed_task,
                        reason: reason.to_string(),
                    }),
                ),
                None,
                None,
            )
            .await;
        }
    }

    async fn dispatch_pending(&mut self) {
        loop {
            let task = self.scheduler.write().await.schedule_next();
            let Some(task) = task else {
                return;
            };
            let task_id = task.id;
            if let Err(error) = self.spawn_agent(task).await {
                self.handle_invariant_failure(task_id, error).await;
            }
        }
    }

    async fn spawn_agent(&mut self, task: Task) -> Result<(), SystemError> {
        let task_id = task.id;
        let agent_id = AgentId::new();
        self.transition_task(task_id, TaskState::Running).await?;

        let creation_timeout = self.remaining_task_time(&task);
        let behavior = match tokio::time::timeout(
            creation_timeout,
            self.behavior_factory.create_behavior(&task, agent_id),
        )
        .await
        {
            Ok(Ok(behavior)) => behavior,
            Ok(Err(error)) => {
                return self
                    .handle_task_failure(
                        task_id,
                        Some(agent_id),
                        SystemError::Agent(AgentError::SpawnFailed(format!(
                            "behavior creation failed: {error}"
                        ))),
                    )
                    .await;
            }
            Err(_) => {
                return self
                    .handle_task_failure(
                        task_id,
                        Some(agent_id),
                        SystemError::Task(TaskError::Timeout(creation_timeout)),
                    )
                    .await;
            }
        };

        let agent = Agent::with_id_and_behavior(agent_id, AgentRole::Worker, vec![], behavior);
        let behavior = agent.behavior.ok_or_else(|| {
            SystemError::Internal(format!("agent {agent_id} was constructed without behavior"))
        })?;
        self.running_agents.write().await.insert(agent_id, task_id);
        self.agent_mailboxes
            .write()
            .await
            .insert(agent_id, agent.mailbox.sender());

        self.publish_event(Event::TaskStarted(task_id), None, None)
            .await;
        self.publish_event(Event::AgentSpawned(agent_id), Some(agent_id), None)
            .await;
        self.publish_event(
            Event::AgentNodeSpawned {
                id: agent_id,
                parent_id: task.owner,
                label: task.kind.clone(),
                task_id,
            },
            Some(agent_id),
            None,
        )
        .await;

        let event_bus = self.event_bus.clone();
        let outcome_tx = self.outcome_tx.clone();
        let remaining = self.remaining_task_time(&task);
        let mut mailbox = agent.mailbox;
        self.agent_tasks.spawn(async move {
            let execution = behavior.execute(&mut mailbox, &event_bus);
            let outcome = match tokio::time::timeout(remaining, execution).await {
                Ok(Ok(output)) => RuntimeOutcome::AgentCompleted(output),
                Ok(Err(error)) => RuntimeOutcome::AgentFailed {
                    task_id,
                    agent_id,
                    error,
                },
                Err(_) => RuntimeOutcome::AgentFailed {
                    task_id,
                    agent_id,
                    error: SystemError::Task(TaskError::Timeout(remaining)),
                },
            };
            if outcome_tx.send(outcome).await.is_err() {
                warn!(task = %task_id, "runtime stopped before agent outcome delivery");
            }
        });
        Ok(())
    }

    fn remaining_task_time(&self, task: &Task) -> Duration {
        let elapsed = self
            .task_started_at
            .get(&task.id)
            .map(Instant::elapsed)
            .unwrap_or_default();
        let budget_remaining =
            Duration::from_secs(task.budget.max_duration_secs).saturating_sub(elapsed);
        let deadline_remaining = task.deadline.map(|deadline| {
            deadline
                .signed_duration_since(Utc::now())
                .to_std()
                .unwrap_or(Duration::ZERO)
        });

        deadline_remaining
            .map(|remaining| remaining.min(budget_remaining))
            .unwrap_or(budget_remaining)
    }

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

    async fn handle_invariant_failure(&mut self, task_id: TaskId, failure: SystemError) {
        error!(task = %task_id, error = %failure, "runtime invariant failure");
        self.committing_tasks.remove(&task_id);
        if let Some(state) = self.task_state(task_id).await
            && !state.is_terminal()
            && let Err(error) = self.transition_task(task_id, TaskState::Cancelled).await
        {
            error!(
                task = %task_id,
                "failed to contain invariant failure with cancellation: {error}"
            );
        }
        self.scheduler.write().await.cancel_task(task_id);
        self.retry_counts.write().await.remove(&task_id);
        self.task_started_at.remove(&task_id);
        let agents = self.remove_agents_for_task(task_id).await;
        Self::signal_shutdown_to(&agents);
        self.publish_event(Event::TaskFailed(task_id, failure), None, None)
            .await;
        self.cancel_dependents(task_id, "runtime invariant failed")
            .await;
    }

    async fn remove_agents_for_task(
        &self,
        task_id: TaskId,
    ) -> Vec<(AgentId, mpsc::Sender<Message>)> {
        let agent_ids = {
            let mut agents = self.running_agents.write().await;
            let ids = agents
                .iter()
                .filter(|(_, registered_task)| **registered_task == task_id)
                .map(|(agent_id, _)| *agent_id)
                .collect::<Vec<_>>();
            agents.retain(|_, registered_task| *registered_task != task_id);
            ids
        };
        let mut mailboxes = self.agent_mailboxes.write().await;
        agent_ids
            .into_iter()
            .filter_map(|agent_id| mailboxes.remove(&agent_id).map(|sender| (agent_id, sender)))
            .collect()
    }

    async fn publish_event(
        &self,
        event: Event,
        agent_id: Option<AgentId>,
        reasoning: Option<String>,
    ) {
        if let Err(error) = self
            .event_bus
            .publish(event, agent_id, reasoning, None)
            .await
        {
            error!("failed to publish runtime observation event: {error}");
        }
    }
}

fn scheduler_system_error(error: SchedulerError) -> SystemError {
    SystemError::Internal(format!("scheduler invariant failed: {error}"))
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use kxai_shared::event::FileChange;
    use kxai_shared::id::SnapshotId;
    use kxai_shared::task::{TaskBudget, ToolPermissions};

    use super::*;
    use crate::agent::{AgentBehavior, BehaviorCreationError};
    use crate::message::Mailbox;
    use crate::validation::{ValidationResult, ValidationStatus};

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
        results: StdMutex<VecDeque<Result<WorkflowResult, SystemError>>>,
    }

    impl ScriptedWorkflow {
        fn committed() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                task_order: StdMutex::new(Vec::new()),
                results: StdMutex::new(VecDeque::new()),
            }
        }

        fn with_results(results: Vec<Result<WorkflowResult, SystemError>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                task_order: StdMutex::new(Vec::new()),
                results: StdMutex::new(results.into()),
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
            _changes: Vec<FileChange>,
            _reasoning: String,
        ) -> Result<WorkflowResult, SystemError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.task_order.lock().unwrap().push(task.id);
            self.results
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(WorkflowResult::Committed(CommitId::new())))
        }
    }

    struct HangingWorkflow {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl WorkflowDriver for HangingWorkflow {
        async fn complete_task(
            &self,
            _task: &Task,
            _agent_id: AgentId,
            _based_on_snapshot: SnapshotId,
            _changes: Vec<FileChange>,
            _reasoning: String,
        ) -> Result<WorkflowResult, SystemError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            std::future::pending().await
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
            tool_permissions: ToolPermissions::default(),
            retry_feedback: vec![],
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
        let workflow = Arc::new(HangingWorkflow {
            calls: AtomicUsize::new(0),
        });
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
                }],
                is_fatal: false,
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

    #[tokio::test]
    async fn failed_dependency_cancels_registered_dependent() {
        let fatal_failure = Ok(WorkflowResult::ValidationFailed {
            results: vec![ValidationResult {
                check_name: "fatal".into(),
                status: ValidationStatus::Failed,
                is_hard: true,
                message: Some("cannot continue".into()),
            }],
            is_fatal: true,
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
}
