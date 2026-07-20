use std::collections::HashMap;
use std::sync::Arc;

use kxai_shared::error::{AgentError, SystemError, TaskError};
use kxai_shared::event::Event;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::message::Message;
use kxai_shared::task::{Task, TaskState};
use tokio::sync::{RwLock, mpsc};
use tracing::{error, info, warn};

use crate::agent::{Agent, AgentRole, BehaviorFactory};
use crate::event::EventBus;
use crate::scheduler::Scheduler;
use crate::task::TaskStateMachine;
use crate::workflow::{WorkflowDriver, WorkflowResult};

pub enum RuntimeCommand {
    SubmitTask(Box<Task>),
    CancelTask(TaskId),
    Shutdown,
}

pub struct Runtime {
    event_bus: Arc<EventBus>,
    scheduler: Arc<RwLock<Scheduler>>,
    workflow_driver: Arc<dyn WorkflowDriver>,
    behavior_factory: Arc<dyn BehaviorFactory>,
    cmd_tx: mpsc::Sender<RuntimeCommand>,
    cmd_rx: mpsc::Receiver<RuntimeCommand>,
    tasks: Arc<RwLock<HashMap<kxai_shared::id::TaskId, Task>>>,
    running_agents: Arc<RwLock<HashMap<kxai_shared::id::AgentId, kxai_shared::id::TaskId>>>,
    retry_counts: Arc<RwLock<HashMap<kxai_shared::id::TaskId, u8>>>,
    agent_mailboxes: Arc<RwLock<HashMap<kxai_shared::id::AgentId, mpsc::Sender<Message>>>>,
    task_locks: Arc<RwLock<HashMap<TaskId, Arc<tokio::sync::Mutex<()>>>>>,
}

impl Runtime {
    pub fn new(
        event_bus: Arc<EventBus>,
        scheduler: Arc<RwLock<Scheduler>>,
        workflow_driver: Arc<dyn WorkflowDriver>,
        behavior_factory: Arc<dyn BehaviorFactory>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(256);
        Self {
            event_bus,
            scheduler,
            workflow_driver,
            behavior_factory,
            cmd_tx,
            cmd_rx,
            tasks: Arc::new(RwLock::new(HashMap::new())),
            running_agents: Arc::new(RwLock::new(HashMap::new())),
            retry_counts: Arc::new(RwLock::new(HashMap::new())),
            agent_mailboxes: Arc::new(RwLock::new(HashMap::new())),
            task_locks: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn command_sender(&self) -> mpsc::Sender<RuntimeCommand> {
        self.cmd_tx.clone()
    }

    pub fn event_bus(&self) -> &Arc<EventBus> {
        &self.event_bus
    }

    pub fn tasks_arc(&self) -> Arc<RwLock<HashMap<TaskId, Task>>> {
        self.tasks.clone()
    }

    pub fn running_agents_arc(&self) -> Arc<RwLock<HashMap<AgentId, TaskId>>> {
        self.running_agents.clone()
    }

    pub fn agent_mailboxes_arc(&self) -> Arc<RwLock<HashMap<AgentId, mpsc::Sender<Message>>>> {
        self.agent_mailboxes.clone()
    }

    pub fn send_to_agent(&self, agent_id: &AgentId, msg: Message) -> Result<(), SystemError> {
        let mailboxes = self.agent_mailboxes.try_read().map_err(|error| {
            SystemError::Internal(format!("agent mailbox registry is busy: {error}"))
        })?;
        match mailboxes.get(agent_id) {
            Some(sender) => sender.try_send(msg).map_err(|e| {
                SystemError::Internal(format!("failed to send message to agent {agent_id}: {e}"))
            }),
            None => Err(SystemError::Internal(format!(
                "agent {agent_id} not found in mailboxes registry"
            ))),
        }
    }

    /// Remove all running-agent and mailbox entries associated with a task.
    /// Returned senders remain usable long enough to deliver shutdown.
    async fn remove_agents_for_task(
        &self,
        task_id: TaskId,
    ) -> Vec<(AgentId, mpsc::Sender<Message>)> {
        let agent_ids: Vec<AgentId> = {
            let mut agents = self.running_agents.write().await;
            let ids = agents
                .iter()
                .filter(|(_, tid)| **tid == task_id)
                .map(|(aid, _)| *aid)
                .collect::<Vec<_>>();
            agents.retain(|_, tid| *tid != task_id);
            ids
        };
        let mut mailboxes = self.agent_mailboxes.write().await;
        agent_ids
            .into_iter()
            .filter_map(|agent_id| mailboxes.remove(&agent_id).map(|sender| (agent_id, sender)))
            .collect()
    }

    pub async fn run(&mut self) {
        info!("kxai runtime starting");

        let mut event_rx = self.event_bus.subscribe(kxai_shared::id::AgentId::new());

        loop {
            tokio::select! {
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(RuntimeCommand::SubmitTask(task)) => {
                            self.handle_submit_task(*task).await;
                        }
                        Some(RuntimeCommand::CancelTask(task_id)) => {
                            info!("cancelling task: {}", task_id);
                            self.handle_cancel_task(task_id).await;
                        }
                        Some(RuntimeCommand::Shutdown) | None => {
                            info!("kxai runtime shutting down");
                            break;
                        }
                    }
                }
                event = event_rx.recv() => {
                    if let Ok(event) = event {
                        self.handle_event(event).await;
                    }
                }
            }
        }
    }

    async fn handle_cancel_task(&self, task_id: TaskId) {
        let Some(task_lock) = self.task_locks.read().await.get(&task_id).cloned() else {
            warn!("cannot cancel unknown task {task_id}");
            return;
        };
        let _task_guard = task_lock.lock().await;
        let mut tasks = self.tasks.write().await;
        let Some(task) = tasks.get_mut(&task_id) else {
            warn!("cannot cancel unknown task {task_id}");
            return;
        };
        if task.state.is_terminal() {
            warn!(
                "task {} already in terminal state {:?}",
                task_id, task.state
            );
            return;
        }
        if let Err(e) = TaskStateMachine::transition(task, TaskState::Cancelled) {
            error!("failed to transition task {} to Cancelled: {}", task_id, e);
            drop(tasks);
            let _ = self
                .event_bus
                .publish(
                    Event::TaskFailed(
                        task_id,
                        SystemError::Internal(format!("failed to cancel task: {e}")),
                    ),
                    None,
                    None,
                    None,
                )
                .await;
            return;
        }
        drop(tasks);

        let agents = self.remove_agents_for_task(task_id).await;
        for (agent_id, sender) in &agents {
            if let Err(error) = sender.try_send(Message::Shutdown) {
                warn!(agent = %agent_id, "failed to deliver cancellation shutdown: {error}");
            }
        }

        // Coordinator-owned sub-tasks must not outlive an explicitly cancelled
        // parent. Queue their cancellation after finishing the current command.
        let agent_ids: Vec<_> = agents.iter().map(|(agent_id, _)| *agent_id).collect();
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
                .send(RuntimeCommand::CancelTask(child_task_id))
                .await
            {
                warn!("failed to queue child task cancellation: {error}");
            }
        }

        self.retry_counts.write().await.remove(&task_id);
        self.scheduler.write().await.cancel_task(task_id);

        // Publish a TaskFailed with a TaskError indicating user cancellation so
        // listeners can distinguish a user-initiated cancel from an internal error.
        let cancel_err = SystemError::Task(TaskError::Cancelled { task_id });

        let _ = self
            .event_bus
            .publish(Event::TaskFailed(task_id, cancel_err), None, None, None)
            .await;
    }

    async fn handle_submit_task(&self, mut task: Task) {
        let task_id = task.id;
        info!("submitting task: {} ({:?})", task_id, task.kind);
        self.task_locks
            .write()
            .await
            .entry(task_id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())));

        if task.dependencies.is_empty() {
            task.state = TaskState::Queued;
            {
                let mut scheduler = self.scheduler.write().await;
                scheduler.enqueue(task.clone());
            }
            self.tasks.write().await.insert(task_id, task);
            let _ = self
                .event_bus
                .publish(Event::TaskCreated(task_id), None, None, None)
                .await;
            self.dispatch_pending().await;
        } else {
            task.state = TaskState::Pending;
            self.tasks.write().await.insert(task_id, task);
            let _ = self
                .event_bus
                .publish(Event::TaskCreated(task_id), None, None, None)
                .await;
        }
    }

    async fn handle_event(&self, event: Event) {
        match event {
            Event::TaskCompleted(task_id, _) => {
                info!("task completed: {}", task_id);
                let mut tasks = self.tasks.write().await;
                if let Some(task) = tasks.get_mut(&task_id) {
                    let _ = TaskStateMachine::transition(task, TaskState::Merged);
                }
                drop(tasks);
                self.remove_agents_for_task(task_id).await;
                self.retry_counts.write().await.remove(&task_id);
                self.scheduler.write().await.complete_task(task_id);
            }
            Event::TaskFailed(task_id, err) => {
                // Check if this is a retryable validation failure
                let should_retry = matches!(&err, SystemError::Task(TaskError::ValidationFailed { is_fatal, .. }) if !is_fatal);

                if should_retry {
                    let mut retry_counts = self.retry_counts.write().await;
                    let attempt = retry_counts.get(&task_id).copied().unwrap_or(0) + 1;
                    let max_retries = {
                        let tasks = self.tasks.read().await;
                        tasks
                            .get(&task_id)
                            .map(|t| t.budget.max_retries)
                            .unwrap_or(3)
                    };

                    if attempt > max_retries {
                        warn!(
                            "task {} retry exhausted after {} attempts",
                            task_id,
                            attempt - 1
                        );
                        let mut tasks = self.tasks.write().await;
                        if let Some(task) = tasks.get_mut(&task_id) {
                            let _ = TaskStateMachine::transition(task, TaskState::RetryExhausted);
                        }
                        drop(tasks);
                        retry_counts.remove(&task_id);
                        self.remove_agents_for_task(task_id).await;
                        self.scheduler.write().await.fail_task(task_id);
                    } else {
                        info!(
                            "task {} validation failed, retry {}/{}",
                            task_id, attempt, max_retries
                        );
                        retry_counts.insert(task_id, attempt);
                        let mut tasks = self.tasks.write().await;

                        // Store validation errors in retry_feedback so the
                        // original task description remains immutable.
                        if let Some(task) = tasks.get_mut(&task_id) {
                            if let SystemError::Task(TaskError::ValidationFailed {
                                reasons, ..
                            }) = &err
                                && !reasons.is_empty()
                            {
                                task.retry_feedback.push(format!(
                                    "Your previous attempt failed validation:\n- {}\nFix the code and try again.",
                                    reasons.join("\n- ")
                                ));
                            }
                            if let Err(e) = TaskStateMachine::transition(task, TaskState::Retry) {
                                error!("failed to transition task {} to Retry: {}", task_id, e);
                                return;
                            }
                            if let Err(e) = TaskStateMachine::transition(task, TaskState::Queued) {
                                error!("failed to transition task {} to Queued: {}", task_id, e);
                                return;
                            }
                        }
                        let queued = tasks.get(&task_id).cloned();
                        drop(tasks);
                        self.remove_agents_for_task(task_id).await;
                        {
                            let mut scheduler = self.scheduler.write().await;
                            scheduler.retry_task(task_id);
                            if let Some(t) = queued {
                                scheduler.enqueue(t);
                            }
                        }
                        self.dispatch_pending().await;
                    }
                } else {
                    warn!("task failed: {}: {}", task_id, err);
                    let mut tasks = self.tasks.write().await;
                    if let Some(task) = tasks.get_mut(&task_id) {
                        let _ = TaskStateMachine::transition(task, TaskState::Failed);
                    }
                    drop(tasks);
                    self.remove_agents_for_task(task_id).await;
                    self.retry_counts.write().await.remove(&task_id);
                    self.scheduler.write().await.fail_task(task_id);
                }
            }
            _ => {}
        }
    }

    async fn dispatch_pending(&self) {
        loop {
            let task = {
                let mut scheduler = self.scheduler.write().await;
                scheduler.schedule_next()
            };

            let Some(task) = task else {
                return;
            };

            self.spawn_agent(task).await;
        }
    }

    /// Spawn a single agent for the given task. Extracted as a separate method
    /// so `dispatch_pending` can loop for parallel scheduling.
    async fn spawn_agent(&self, task: Task) {
        let task_id = task.id;
        let agent_id = kxai_shared::id::AgentId::new();
        let behavior = match self.behavior_factory.create_behavior(&task, agent_id).await {
            Ok(behavior) => behavior,
            Err(err) => {
                error!("failed to create behavior for task {}: {}", task_id, err);
                let _ = self
                    .event_bus
                    .publish(
                        Event::TaskFailed(
                            task_id,
                            SystemError::Agent(AgentError::SpawnFailed(format!(
                                "behavior creation failed: {err}"
                            ))),
                        ),
                        None,
                        None,
                        None,
                    )
                    .await;
                return;
            }
        };

        let agent = Agent::with_id_and_behavior(agent_id, AgentRole::Worker, vec![], behavior);
        let behavior = match agent.behavior {
            Some(behavior) => behavior,
            None => {
                error!(
                    "expected behavior from Agent::with_id_and_behavior for agent_id {}",
                    agent_id
                );
                return;
            }
        };

        {
            let mut tasks = self.tasks.write().await;
            if let Some(t) = tasks.get_mut(&task_id) {
                let _ = crate::task::TaskStateMachine::transition(t, TaskState::Running);
            }
        }
        self.running_agents.write().await.insert(agent_id, task_id);

        let mailbox_sender = agent.mailbox.sender();
        self.agent_mailboxes
            .write()
            .await
            .insert(agent_id, mailbox_sender);

        let _ = self
            .event_bus
            .publish(Event::TaskStarted(task_id), None, None, None)
            .await;
        let _ = self
            .event_bus
            .publish(Event::AgentSpawned(agent_id), Some(agent_id), None, None)
            .await;
        let _ = self
            .event_bus
            .publish(
                Event::AgentNodeSpawned {
                    id: agent_id,
                    parent_id: task.owner,
                    label: task.kind.clone(),
                    task_id,
                },
                Some(agent_id),
                None,
                None,
            )
            .await;

        let event_bus = self.event_bus.clone();
        let workflow_driver = self.workflow_driver.clone();
        let tasks = self.tasks.clone();
        let task_lock = self
            .task_locks
            .write()
            .await
            .entry(task_id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        let mut mailbox = agent.mailbox;

        tokio::spawn(async move {
            match behavior.execute(&mut mailbox, &event_bus).await {
                Ok(output) => {
                    // Serialize the commit boundary with explicit cancellation.
                    // Whichever acquires this per-task lock first wins: cancellation
                    // prevents workflow entry, while a completed commit becomes final
                    // before a later cancellation can be accepted.
                    let _task_guard = task_lock.lock().await;
                    let task = {
                        let tasks = tasks.read().await;
                        tasks.get(&output.task_id).cloned()
                    };
                    let Some(task) = task else {
                        let _ = event_bus
                            .publish(
                                Event::TaskFailed(
                                    output.task_id,
                                    SystemError::Internal(
                                        "task disappeared before workflow completion".into(),
                                    ),
                                ),
                                Some(output.agent_id),
                                None,
                                None,
                            )
                            .await;
                        return;
                    };
                    if task.state == TaskState::Cancelled {
                        info!(task = %output.task_id, "discarding output from cancelled task");
                        return;
                    }

                    let _ = event_bus
                        .publish(
                            Event::AIThinkCompleted {
                                agent_id: output.agent_id,
                                task_id: output.task_id,
                                token_usage: output.token_usage,
                                latency_ms: output.latency_ms,
                                model: output.model.clone(),
                            },
                            Some(output.agent_id),
                            Some(output.reasoning.clone()),
                            None,
                        )
                        .await;
                    let summary = if output.reasoning.len() > 200 {
                        format!("{}...", &output.reasoning[..200])
                    } else {
                        output.reasoning.clone()
                    };
                    let _ = event_bus
                        .publish(
                            Event::AgentNodeOutput {
                                id: output.agent_id,
                                task_id: output.task_id,
                                summary,
                            },
                            Some(output.agent_id),
                            None,
                            None,
                        )
                        .await;

                    match workflow_driver
                        .complete_task(
                            &task,
                            output.agent_id,
                            output.snapshot_id,
                            output.changes,
                            output.reasoning,
                        )
                        .await
                    {
                        Ok(result) => match result {
                            WorkflowResult::Committed(commit_id) => {
                                {
                                    let mut tasks = tasks.write().await;
                                    if let Some(task) = tasks.get_mut(&output.task_id)
                                        && task.state == TaskState::Running
                                    {
                                        let _ =
                                            TaskStateMachine::transition(task, TaskState::Passed);
                                        let _ =
                                            TaskStateMachine::transition(task, TaskState::Merged);
                                    }
                                }
                                let _ = event_bus
                                    .publish(
                                        Event::CommitAccepted {
                                            id: commit_id,
                                            agent: output.agent_id,
                                        },
                                        Some(output.agent_id),
                                        None,
                                        None,
                                    )
                                    .await;
                                let _ = event_bus
                                    .publish(
                                        Event::TaskCompleted(output.task_id, Ok(())),
                                        Some(output.agent_id),
                                        None,
                                        None,
                                    )
                                    .await;
                            }
                            WorkflowResult::ValidationFailed { results, is_fatal } => {
                                let reasons: Vec<String> = results
                                    .iter()
                                    .filter(|r| !r.passed)
                                    .map(|r| {
                                        let msg = r.message.as_deref().unwrap_or("failed");
                                        format!("{}: {}", r.check_name, msg)
                                    })
                                    .collect();
                                let err = SystemError::Task(TaskError::ValidationFailed {
                                    reasons,
                                    is_fatal,
                                });
                                let _ = event_bus
                                    .publish(
                                        Event::TaskFailed(output.task_id, err),
                                        Some(output.agent_id),
                                        None,
                                        None,
                                    )
                                    .await;
                            }
                        },
                        Err(e) => {
                            let _ = event_bus
                                .publish(
                                    Event::TaskFailed(output.task_id, e),
                                    Some(output.agent_id),
                                    None,
                                    None,
                                )
                                .await;
                        }
                    }
                }
                Err(e) => {
                    let _task_guard = task_lock.lock().await;
                    let cancelled = tasks
                        .read()
                        .await
                        .get(&task_id)
                        .is_some_and(|task| task.state == TaskState::Cancelled);
                    if !cancelled {
                        let sys_err = SystemError::Agent(e);
                        let _ = event_bus
                            .publish(
                                Event::TaskFailed(task_id, sys_err),
                                Some(agent_id),
                                None,
                                None,
                            )
                            .await;
                    }
                }
            }
        });
    }

    pub async fn shutdown(&self) {
        let _ = self.cmd_tx.send(RuntimeCommand::Shutdown).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use chrono::Utc;
    use kxai_shared::event::FileChange;
    use kxai_shared::id::{CommitId, SnapshotId};
    use kxai_shared::task::{TaskBudget, ToolPermissions};

    use super::*;
    use crate::agent::{AgentBehavior, AgentOutput, BehaviorCreationError};

    struct WaitingBehavior;

    #[async_trait]
    impl AgentBehavior for WaitingBehavior {
        async fn execute(
            &self,
            mailbox: &mut crate::message::Mailbox,
            _bus: &EventBus,
        ) -> Result<AgentOutput, AgentError> {
            let mut receiver = mailbox.receiver().ok_or_else(|| {
                AgentError::SpawnFailed("test mailbox receiver unavailable".into())
            })?;
            match receiver.recv().await {
                Some(Message::Shutdown) => Err(AgentError::SpawnFailed("cancelled by test".into())),
                _ => Err(AgentError::SpawnFailed("mailbox closed".into())),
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

    struct CountingWorkflow {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl WorkflowDriver for CountingWorkflow {
        async fn complete_task(
            &self,
            _task: &Task,
            _agent_id: AgentId,
            _based_on_snapshot: SnapshotId,
            _changes: Vec<FileChange>,
            _reasoning: String,
        ) -> Result<WorkflowResult, SystemError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(WorkflowResult::Committed(CommitId::new()))
        }
    }

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "cancellation test".into(),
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

    #[tokio::test]
    async fn cancelling_running_task_stops_worker_and_cleans_registries() {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow_calls = Arc::new(AtomicUsize::new(0));
        let mut runtime = Runtime::new(
            event_bus.clone(),
            scheduler,
            Arc::new(CountingWorkflow {
                calls: workflow_calls.clone(),
            }),
            Arc::new(WaitingFactory),
        );
        let command_sender = runtime.command_sender();
        let tasks = runtime.tasks_arc();
        let running_agents = runtime.running_agents_arc();
        let mailboxes = runtime.agent_mailboxes_arc();
        let mut events = event_bus.subscribe(AgentId::new());
        let task = task();
        let task_id = task.id;
        let runtime_handle = tokio::spawn(async move { runtime.run().await });

        command_sender
            .send(RuntimeCommand::SubmitTask(Box::new(task)))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if matches!(events.recv().await, Ok(Event::TaskStarted(id)) if id == task_id) {
                    break;
                }
            }
        })
        .await
        .unwrap();

        command_sender
            .send(RuntimeCommand::CancelTask(task_id))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let cancelled = tasks
                    .read()
                    .await
                    .get(&task_id)
                    .is_some_and(|task| task.state == TaskState::Cancelled);
                if cancelled
                    && running_agents.read().await.is_empty()
                    && mailboxes.read().await.is_empty()
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        assert_eq!(workflow_calls.load(Ordering::SeqCst), 0);
        command_sender.send(RuntimeCommand::Shutdown).await.unwrap();
        runtime_handle.await.unwrap();
    }
}
