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
        let mailboxes = self.agent_mailboxes.blocking_read();
        match mailboxes.get(agent_id) {
            Some(sender) => sender.try_send(msg).map_err(|e| {
                SystemError::Internal(format!("failed to send message to agent {agent_id}: {e}"))
            }),
            None => Err(SystemError::Internal(format!(
                "agent {agent_id} not found in mailboxes registry"
            ))),
        }
    }

    /// Remove all agent mailboxes associated with a task (cleanup).
    async fn unregister_mailboxes_for_task(&self, task_id: TaskId) {
        let agent_ids: Vec<AgentId> = {
            let agents = self.running_agents.read().await;
            agents
                .iter()
                .filter(|(_, tid)| **tid == task_id)
                .map(|(aid, _)| *aid)
                .collect()
        };
        if agent_ids.is_empty() {
            return;
        }
        let mut mailboxes = self.agent_mailboxes.write().await;
        for aid in &agent_ids {
            mailboxes.remove(aid);
        }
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
        let mut tasks = self.tasks.write().await;
        if let Some(task) = tasks.get_mut(&task_id) {
            if task.state.is_terminal() {
                warn!(
                    "task {} already in terminal state {:?}",
                    task_id, task.state
                );
                return;
            }
            // Attempt to transition to Cancelled and abort if it fails to avoid
            // leaving the system in an inconsistent state.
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
        }
        drop(tasks);
        // Only perform cancellation side-effects after a successful transition.
        self.running_agents
            .write()
            .await
            .retain(|_, v| *v != task_id);
        self.unregister_mailboxes_for_task(task_id).await;
        self.retry_counts.write().await.remove(&task_id);
        // Inform scheduler the task was cancelled (treated like a failure for resource accounting).
        self.scheduler.write().await.fail_task(task_id);

        // Publish a TaskFailed with a TaskError indicating user cancellation so
        // listeners can distinguish a user-initiated cancel from an internal error.
        let cancel_err = SystemError::Task(TaskError::DependencyFailed {
            task_id,
            reason: "cancelled by user".into(),
        });

        let _ = self
            .event_bus
            .publish(Event::TaskFailed(task_id, cancel_err), None, None, None)
            .await;
    }

    async fn handle_submit_task(&self, mut task: Task) {
        let task_id = task.id;
        info!("submitting task: {} ({:?})", task_id, task.kind);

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
                self.running_agents
                    .write()
                    .await
                    .retain(|_, v| *v != task_id);
                self.unregister_mailboxes_for_task(task_id).await;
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
                        self.running_agents
                            .write()
                            .await
                            .retain(|_, v| *v != task_id);
                        self.unregister_mailboxes_for_task(task_id).await;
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
                        self.running_agents
                            .write()
                            .await
                            .retain(|_, v| *v != task_id);
                        self.unregister_mailboxes_for_task(task_id).await;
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
                    self.running_agents
                        .write()
                        .await
                        .retain(|_, v| *v != task_id);
                    self.unregister_mailboxes_for_task(task_id).await;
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
        let mut mailbox = agent.mailbox;

        tokio::spawn(async move {
            match behavior.execute(&mut mailbox, &event_bus).await {
                Ok(output) => {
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
        });
    }

    pub async fn shutdown(&self) {
        let _ = self.cmd_tx.send(RuntimeCommand::Shutdown).await;
    }
}
