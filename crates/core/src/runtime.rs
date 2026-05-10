use std::sync::Arc;

use kxai_shared::event::Event;
use kxai_shared::task::{Task, TaskState};
use tokio::sync::{RwLock, mpsc};
use tracing::info;

use crate::agent::{Agent, AgentRole};
use crate::event::EventBus;
use crate::scheduler::Scheduler;

pub enum RuntimeCommand {
    SubmitTask(Task),
    Shutdown,
}

pub struct Runtime {
    event_bus: Arc<EventBus>,
    scheduler: Arc<RwLock<Scheduler>>,
    cmd_tx: mpsc::Sender<RuntimeCommand>,
    cmd_rx: mpsc::Receiver<RuntimeCommand>,
    agents: Arc<RwLock<Vec<Agent>>>,
}

impl Runtime {
    pub fn new(event_bus: Arc<EventBus>, scheduler: Arc<RwLock<Scheduler>>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(256);
        Self {
            event_bus,
            scheduler,
            cmd_tx,
            cmd_rx,
            agents: Arc::new(RwLock::new(Vec::new())),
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
        self.event_bus
            .publish(Event::Tick, None, None, None)
            .await
            .ok();

        while let Some(cmd) = self.cmd_rx.recv().await {
            match cmd {
                RuntimeCommand::SubmitTask(task) => {
                    self.handle_submit_task(task).await;
                }
                RuntimeCommand::Shutdown => {
                    info!("kxai runtime shutting down");
                    break;
                }
            }
        }
    }

    async fn handle_submit_task(&self, mut task: Task) {
        let task_id = task.id;
        info!("submitting task: {} ({:?})", task_id, task.kind);

        task.state = TaskState::Queued;
        {
            let mut scheduler = self.scheduler.write().await;
            scheduler.enqueue(task);
        }

        self.event_bus
            .publish(Event::TaskCreated(task_id), None, None, None)
            .await
            .ok();

        self.dispatch_pending().await;
    }

    async fn dispatch_pending(&self) {
        let task = {
            let mut scheduler = self.scheduler.write().await;
            scheduler.schedule_next()
        };

        if let Some(task) = task {
            self.event_bus
                .publish(Event::TaskStarted(task.id), None, None, None)
                .await
                .ok();

            let agent = Agent::new(AgentRole::Worker, vec![]);
            let agent_id = agent.id;

            {
                let mut agents = self.agents.write().await;
                agents.push(agent);
            }

            self.event_bus
                .publish(Event::AgentSpawned(agent_id), Some(agent_id), None, None)
                .await
                .ok();
        }
    }

    pub async fn shutdown(&self) {
        self.cmd_tx.send(RuntimeCommand::Shutdown).await.ok();
    }
}
