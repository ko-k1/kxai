//! Task cancellation and cascading cancellation of dependents and children.

use super::*;

impl Runtime {
    pub(super) async fn handle_cancel_task(&mut self, task_id: TaskId) -> Result<(), RuntimeError> {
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
        self.end_attempt(task_id, AttemptOutcome::Cancelled).await;

        let agents = self.remove_agents_for_task(task_id).await;
        Self::signal_shutdown_to(&agents);
        for (agent_id, _) in &agents {
            self.finish_agent(*agent_id, LifecycleState::Cancelled)
                .await;
        }
        let children = self.coordinator_children(&agents).await;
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
        // WHY inline, not queued: this runs on the runtime's own task, the
        // only consumer of its bounded command queue. Sending each child's
        // cancellation into that queue blocked forever once it was full.
        for child_task_id in children {
            if let Err(error) = Box::pin(self.handle_cancel_task(child_task_id)).await {
                warn!(task = %child_task_id, "child cancellation failed: {error}");
            }
        }
        self.resume_parent_after(task_id).await;
        self.dispatch_pending().await;
        Ok(())
    }

    /// Cancels the unfinished children `agents` started, and theirs in turn.
    ///
    /// WHY: a child belongs to its parent's attempt (Roadmap 4.1). Once that
    /// attempt ends without a commit, a child still running would commit
    /// for a parent that failed, or race the parent's next attempt.
    pub(super) async fn cancel_children_of(&mut self, agents: &[(AgentId, mpsc::Sender<Message>)]) {
        for child_task_id in self.coordinator_children(agents).await {
            info!(task = %child_task_id, "cancelling a child of an ended attempt");
            if let Err(error) = Box::pin(self.handle_cancel_task(child_task_id)).await {
                warn!(task = %child_task_id, "child cancellation failed: {error}");
            }
        }
    }

    /// Unfinished tasks submitted by the cancelled coordinator `agents`.
    async fn coordinator_children(
        &self,
        agents: &[(AgentId, mpsc::Sender<Message>)],
    ) -> Vec<TaskId> {
        let agent_ids: HashSet<_> = agents.iter().map(|(agent_id, _)| *agent_id).collect();
        self.tasks
            .read()
            .await
            .values()
            .filter(|task| {
                task.owner.is_some_and(|owner| agent_ids.contains(&owner))
                    && !task.state.is_terminal()
            })
            .map(|task| task.id)
            .collect()
    }

    pub(super) async fn cancel_dependents(&mut self, failed_task: TaskId, reason: &str) {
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
}
