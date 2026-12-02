//! Task submission: dependency admission and submission failures.

use super::*;

impl Runtime {
    pub(super) async fn handle_submit_task(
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
            // WHY siblings only: an ordered step waits for the earlier steps
            // of its own split task (I-051 S4b); waiting for any other task
            // could hold the parent's yielded slot on work it does not own.
            let siblings_only = {
                let tasks = self.tasks.read().await;
                task.dependencies.iter().all(|dependency| {
                    tasks
                        .get(dependency)
                        .is_some_and(|sibling| sibling.owner == Some(parent_agent))
                })
            };
            if !siblings_only {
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
            // WHY the system checks, not the agent: an agent cannot widen
            // its own grants by handing them to a child (ADR-0013).
            let limits = self.spawn_limits;
            let (depth, started) = {
                let tasks = self.tasks.read().await;
                let started = tasks
                    .values()
                    .filter(|child| {
                        child.parent == Some(parent_task) && child.owner == Some(parent_agent)
                    })
                    .count();
                (
                    chain_depth(&tasks, parent_task, limits.max_depth) + 1,
                    started,
                )
            };
            let admitted = match self.agent_authority.read().await.get(&parent_agent) {
                Some(_) if depth > limits.max_depth => Err(AuthorityError::TooDeep {
                    depth,
                    max: limits.max_depth,
                }),
                Some(authority) => authority.admits_child(&task, Utc::now()).and_then(|()| {
                    if authority.role == Role::Implementer && started >= limits.max_children {
                        Err(AuthorityError::TooManyChildren {
                            agent: parent_agent,
                            max: limits.max_children,
                        })
                    } else {
                        Ok(())
                    }
                }),
                None => Err(AuthorityError::NoSpawnGrant(parent_agent)),
            };
            if let Err(source) = admitted {
                use koteli_shared::event::{
                    DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, SecurityDecision,
                };
                let decision = SecurityDecision::new(
                    DecisionOutcome::Denied,
                    DecisionPoint::ChildAuthority,
                    DecidedBy::Policy,
                    task_id.to_string(),
                    DecisionAction::Spawn,
                )
                .with_task(task_id)
                .with_agent(parent_agent)
                .with_reason(source.to_string());
                self.publish_event(Event::SecurityDecision(decision), Some(parent_agent), None)
                    .await;
                let error = RuntimeError::ChildOutsideAuthority { task_id, source };
                warn!(task = %task_id, parent = %parent_agent, %error, "child task refused");
                self.publish_submission_failure(task_id, error.to_string())
                    .await;
                return Err(error);
            }
            Some(parent_task)
        } else {
            None
        };
        // WHY: the runtime, not each agent, links a child task to its parent
        // and to the session the parent belongs to (ADR-0012).
        if let Some(parent_task) = yielding_task {
            task.parent = Some(parent_task);
            let parent = self.tasks.read().await.get(&parent_task).cloned();
            if let Some(parent) = parent {
                task.session = parent.session.clone();
                // WHY: a split task's steps run on the model the turn that
                // delegated it chose, not the daemon's startup model (F21).
                if task.model.is_none() {
                    task.model = parent.model.clone();
                }
                // WHY: the same for a turn that answered on a picked
                // profile (I-083 R1).
                if task.model_profile.is_none() {
                    task.model_profile = parent.model_profile.clone();
                }
                // WHY the parent's end: a child started late in its parent's
                // run would otherwise get a whole budget of its own and run
                // until the parent's timeout cancels it.
                let parent_ends = chrono::Duration::from_std(self.remaining_task_time(&parent))
                    .ok()
                    .and_then(|remaining| Utc::now().checked_add_signed(remaining));
                if let Some(parent_ends) = parent_ends {
                    task.deadline = Some(
                        task.deadline
                            .map_or(parent_ends, |own| own.min(parent_ends)),
                    );
                }
            }
        }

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
        // WHY after the child is recorded: the parent waits on its
        // unfinished children, so the wait begins once one exists.
        if let Some(parent_agent) = yielding_agent
            && self.agent_state(parent_agent) == Some(LifecycleState::Running)
        {
            self.advance_agent(parent_agent, LifecycleState::Waiting)
                .await;
        }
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
}

/// How many tasks the chain ending at `task_id` holds, counting it and
/// every parent the runtime still knows.
fn chain_depth(tasks: &HashMap<TaskId, Task>, task_id: TaskId, max_depth: usize) -> usize {
    std::iter::successors(Some(task_id), |id| {
        tasks.get(id).and_then(|task| task.parent)
    })
    // INVARIANT: the runtime sets `parent` only to an earlier task, so a
    // chain never loops; the bound just keeps a corrupt map finite.
    .take(max_depth + 1)
    .count()
}
