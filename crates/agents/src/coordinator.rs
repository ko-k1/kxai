use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, AgentOutput};
use kxai_core::event::EventBus;
use kxai_core::message::Mailbox;
use kxai_core::runtime::RuntimeCommand;
use kxai_shared::error::AgentError;
use kxai_shared::event::Event;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::message::Message as MailboxMessage;
use kxai_shared::task::{ContextKind, ContextRef, Scope, Task};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

pub struct CoordinatorAgent {
    task: Task,
    agent_id: AgentId,
    cmd_tx: mpsc::Sender<RuntimeCommand>,
    event_bus: Arc<EventBus>,
}

impl CoordinatorAgent {
    pub fn new(
        task: Task,
        agent_id: AgentId,
        cmd_tx: mpsc::Sender<RuntimeCommand>,
        event_bus: Arc<EventBus>,
    ) -> Self {
        Self {
            task,
            agent_id,
            cmd_tx,
            event_bus,
        }
    }

    fn decompose(&self) -> Vec<Task> {
        let paths = self.task.target_paths();
        if paths.len() <= 1 {
            return vec![];
        }

        let mut sub_tasks = Vec::new();
        for path in &paths {
            let is_writable = self.task.writable_paths().iter().any(|p| p == path);
            let sub_task = Task {
                id: TaskId::new(),
                description: format!(
                    "{} — {}",
                    self.task.description,
                    path.display()
                ),
                kind: self.task.kind.clone(),
                state: kxai_shared::task::TaskState::Pending,
                priority: self.task.priority,
                dependencies: vec![],
                owner: Some(self.agent_id),
                context_refs: vec![ContextRef {
                    kind: ContextKind::File,
                    id: path.to_string_lossy().to_string(),
                    scope: if is_writable { Scope::ReadWrite } else { Scope::ReadOnly },
                }],
                budget: self.task.budget.clone(),
                created_at: self.task.created_at,
                deadline: self.task.deadline,
                agent_profile: self.task.agent_profile.clone(),
                tool_permissions: self.task.tool_permissions,
                retry_feedback: Vec::new(),
            };
            sub_tasks.push(sub_task);
        }
        sub_tasks
    }
}

#[async_trait]
impl AgentBehavior for CoordinatorAgent {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
        _bus: &EventBus,
    ) -> Result<AgentOutput, AgentError> {
        let sub_tasks = self.decompose();
        if sub_tasks.is_empty() {
            return Err(AgentError::SpawnFailed(
                "task has no sub-tasks to delegate — single-file tasks do not need coordination"
                    .into(),
            ));
        }

        let sub_task_ids: HashSet<TaskId> = sub_tasks.iter().map(|t| t.id).collect();
        info!(
            agent = %self.agent_id,
            task = %self.task.id,
            sub_tasks = sub_tasks.len(),
            "coordinator decomposing task"
        );

        // Subscribe to event bus BEFORE submitting to avoid race
        let mut event_rx = self.event_bus.subscribe(self.agent_id);
        let mut mailbox_rx = mailbox.receiver();

        // Submit sub-tasks
        for sub_task in &sub_tasks {
            info!(
                agent = %self.agent_id,
                sub_task = %sub_task.id,
                "coordinator submitting sub-task"
            );
            self.cmd_tx
                .send(RuntimeCommand::SubmitTask(sub_task.clone()))
                .await
                .map_err(|e| {
                    AgentError::SpawnFailed(format!("failed to submit sub-task: {e}"))
                })?;
        }

        // Wait for all sub-tasks to complete
        let mut completed: HashSet<TaskId> = HashSet::new();
        let mut failed: Vec<(TaskId, String)> = Vec::new();

        loop {
            tokio::select! {
                event = event_rx.recv() => {
                    match event {
                        Ok(Event::TaskCompleted(tid, _)) => {
                            if sub_task_ids.contains(&tid) {
                                info!(agent = %self.agent_id, sub_task = %tid, "sub-task completed");
                                completed.insert(tid);
                            }
                        }
                        Ok(Event::TaskFailed(tid, err)) => {
                            if sub_task_ids.contains(&tid) {
                                warn!(agent = %self.agent_id, sub_task = %tid, error = %err, "sub-task failed");
                                completed.insert(tid);
                                failed.push((tid, err.to_string()));
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            warn!(agent = %self.agent_id, lagged = n, "coordinator event bus lagged");
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            error!(agent = %self.agent_id, "coordinator event bus closed");
                            break;
                        }
                    }
                }
                msg = async {
                    mailbox_rx.as_mut()?.recv().await
                } => {
                    match msg {
                        Some(MailboxMessage::Shutdown) => {
                            info!(agent = %self.agent_id, task = %self.task.id, "coordinator received shutdown");
                            return Err(AgentError::SpawnFailed(
                                "coordinator cancelled via shutdown message".into(),
                            ));
                        }
                        Some(_) => {}
                        None => {
                            warn!(agent = %self.agent_id, "coordinator mailbox closed");
                            break;
                        }
                    }
                }
            }

            if completed.len() == sub_tasks.len() {
                break;
            }
        }

        let total_tokens: u64 = 0;
        info!(
            agent = %self.agent_id,
            task = %self.task.id,
            completed = completed.len(),
            failed = failed.len(),
            "coordinator finished"
        );

        Ok(AgentOutput {
            task_id: self.task.id,
            agent_id: self.agent_id,
            changes: vec![],
            reasoning: if failed.is_empty() {
                format!(
                    "Coordinated {} sub-tasks, all completed successfully",
                    completed.len()
                )
            } else {
                format!(
                    "Coordinated {} sub-tasks, {} succeeded, {} failed: {:?}",
                    sub_tasks.len(),
                    completed.len() - failed.len(),
                    failed.len(),
                    failed
                )
            },
            token_usage: total_tokens,
            latency_ms: 0,
            model: String::new(),
            snapshot_id: kxai_shared::id::SnapshotId::new(),
        })
    }
}
