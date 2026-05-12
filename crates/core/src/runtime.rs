use std::collections::HashMap;
use std::sync::Arc;

use kxai_shared::error::{AgentError, SystemError};
use kxai_shared::event::Event;
use kxai_shared::task::{Task, TaskState};
use tokio::sync::{RwLock, mpsc};
use tracing::{error, info, warn};

use crate::agent::{Agent, AgentRole, BehaviorFactory};
use crate::event::EventBus;
use crate::scheduler::Scheduler;
use crate::workflow::WorkflowDriver;

pub enum RuntimeCommand {
    SubmitTask(Task),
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
        }
    }

    pub fn command_sender(&self) -> mpsc::Sender<RuntimeCommand> {
        self.cmd_tx.clone()
    }

    pub fn event_bus(&self) -> &Arc<EventBus> {
        &self.event_bus
    }

    pub async fn run(&mut self) {
        info!("kxai runtime starting");

        let mut event_rx = self.event_bus.subscribe(kxai_shared::id::AgentId::new());

        loop {
            tokio::select! {
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(RuntimeCommand::SubmitTask(task)) => {
                            self.handle_submit_task(task).await;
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
            let _ = self.event_bus.publish(Event::TaskCreated(task_id), None, None, None).await;
            self.dispatch_pending().await;
        } else {
            task.state = TaskState::Pending;
            self.tasks.write().await.insert(task_id, task);
            let _ = self.event_bus.publish(Event::TaskCreated(task_id), None, None, None).await;
        }
    }

    async fn handle_event(&self, event: Event) {
        match event {
            Event::TaskCompleted(task_id, _) => {
                info!("task completed: {}", task_id);
                let mut tasks = self.tasks.write().await;
                if let Some(task) = tasks.get_mut(&task_id) {
                    let _ = crate::task::TaskStateMachine::transition(task, TaskState::Merged);
                }
                drop(tasks);
                self.running_agents.write().await.retain(|_, v| *v != task_id);
            }
            Event::TaskFailed(task_id, err) => {
                warn!("task failed: {}: {}", task_id, err);
                let mut tasks = self.tasks.write().await;
                if let Some(task) = tasks.get_mut(&task_id) {
                    let _ = crate::task::TaskStateMachine::transition(task, TaskState::Failed);
                }
                drop(tasks);
                self.running_agents.write().await.retain(|_, v| *v != task_id);
            }
            _ => {}
        }
    }

    async fn dispatch_pending(&self) {
        let task = {
            let mut scheduler = self.scheduler.write().await;
            scheduler.schedule_next()
        };

        let Some(task) = task else {
            return;
        };

        let task_id = task.id;
        let agent_id = kxai_shared::id::AgentId::new();
        let behavior = match self.behavior_factory.create_behavior(&task, agent_id).await {
            Ok(behavior) => behavior,
            Err(err) => {
                error!("failed to create behavior for task {}: {}", task_id, err);
                let _ = self.event_bus.publish(
                    Event::TaskFailed(task_id, SystemError::Agent(AgentError::SpawnFailed(format!("behavior creation failed: {err}")))),
                    None,
                    None,
                    None,
                ).await;
                return;
            }
        };

        let agent = Agent::with_id_and_behavior(agent_id, AgentRole::Worker, vec![], behavior);
        let behavior = match agent.behavior {
            Some(behavior) => behavior,
            None => {
                error!("expected behavior from Agent::with_id_and_behavior for agent_id {}", agent_id);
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

        let _ = self.event_bus.publish(Event::TaskStarted(task_id), None, None, None).await;
        let _ = self.event_bus.publish(Event::AgentSpawned(agent_id), Some(agent_id), None, None).await;

        let event_bus = self.event_bus.clone();
        let workflow_driver = self.workflow_driver.clone();
        let mut mailbox = agent.mailbox;

        tokio::spawn(async move {
            match behavior.execute(&mut mailbox, &event_bus).await {
                Ok(output) => {
                    match workflow_driver.complete_task(
                        output.task_id,
                        output.agent_id,
                        output.changes,
                        output.reasoning,
                    ).await {
                        Ok(_commit_id) => {
                            let _ = event_bus.publish(
                                Event::TaskCompleted(output.task_id, Ok(())),
                                Some(output.agent_id),
                                None, None,
                            ).await;
                        }
                        Err(e) => {
                            let _ = event_bus.publish(
                                Event::TaskFailed(output.task_id, e),
                                Some(output.agent_id),
                                None, None,
                            ).await;
                        }
                    }
                }
                Err(e) => {
                    let sys_err = SystemError::Agent(e);
                    let _ = event_bus.publish(
                        Event::TaskFailed(task_id, sys_err),
                        Some(agent_id),
                        None, None,
                    ).await;
                }
            }
        });
    }

    pub async fn shutdown(&self) {
        let _ = self.cmd_tx.send(RuntimeCommand::Shutdown).await;
    }
}
