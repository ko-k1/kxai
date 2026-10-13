//! Dispatching ready tasks onto agents and reclaiming agent slots.

use super::*;

impl Runtime {
    pub(super) async fn dispatch_pending(&mut self) {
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
        // WHY at first dispatch: the budget limits agent and workflow
        // execution (docs/core/task-system.md). Started at submission, time
        // spent queued for a worker or a dependency was charged to it, and a
        // long wait failed the task with a zero budget before it ever ran.
        // A retry keeps the first start, so the budget spans all attempts.
        self.task_started_at
            .entry(task_id)
            .or_insert_with(Instant::now);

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

    pub(super) fn remaining_task_time(&self, task: &Task) -> Duration {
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

    pub(super) async fn remove_agents_for_task(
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
}
