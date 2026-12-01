//! Agent outcome handling: completion, commit, failure and invariant breaches.

use super::*;
use crate::agent::ChangeCheckUse;
use crate::re_evaluation::{cheapest_attempt_time, no_progress};
use crate::repository::content_hash;
use crate::verification::assess;
use crate::workflow::{ASSUMPTIONS_CHECK, READS_CHECK};
use koteli_shared::error::{BudgetKind, RepoError};
use koteli_shared::event::{ChangeType, ChatStaleRead, FileChange, ReadDependency, StaleRead};
use koteli_shared::task::RiskAssessment;

/// A file a proposal changes, with the hash of what it holds once the
/// change commits: `None` when the change deletes it.
#[derive(Debug, Clone)]
pub(super) struct ChangedFile {
    path: String,
    hash: Option<String>,
}

impl ChangedFile {
    fn of(change: &FileChange) -> Self {
        Self {
            path: change.path.clone(),
            hash: (change.change_type != ChangeType::Delete)
                .then(|| content_hash(&change.new_content)),
        }
    }
}

impl From<crate::snapshot_pins::CommittedFile> for ChangedFile {
    fn from(file: crate::snapshot_pins::CommittedFile) -> Self {
        Self {
            path: file.path,
            hash: file.hash,
        }
    }
}

/// Whose commit made a running task's reads stale.
#[derive(Debug, Clone)]
pub(super) enum StaleBy {
    Task(TaskId),
    /// A turn of this chat session.
    Chat(String),
}

impl std::fmt::Display for StaleBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Task(task_id) => write!(f, "task {task_id}"),
            Self::Chat(session) => write!(f, "chat {session}"),
        }
    }
}

/// The files in `changed` that `reads` last read, or based a change on, at
/// a version other than the one committed; sorted.
fn stale_paths(
    reads: &WorkspaceRepository,
    changed: &[ChangedFile],
) -> Result<Vec<String>, RepoError> {
    let mut paths = Vec::new();
    for file in changed {
        if let Some(read) = reads.read_hash(&file.path)?
            && file.hash.as_ref() != Some(&read)
        {
            paths.push(file.path.clone());
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The `dependents` edges whose file `reads` read, the commit left
/// unchanged, and whose changed file `reads` did not already read at its
/// committed version; sorted.
///
/// WHY not when it read the new version: it has seen what its read file
/// now relies on.
fn affected_reads(
    reads: &WorkspaceRepository,
    changed: &[ChangedFile],
    dependents: &[ReadDependency],
) -> Result<Vec<ReadDependency>, RepoError> {
    let mut affected = Vec::new();
    for edge in dependents {
        let Some(target) = changed.iter().find(|file| file.path == edge.depends_on) else {
            continue;
        };
        if changed.iter().any(|file| file.path == edge.path)
            || reads.read_hash(&edge.path)?.is_none()
        {
            continue;
        }
        if target.hash.is_some() && reads.read_hash(&target.path)? == target.hash {
            continue;
        }
        // WHY not past a middle file the worker read: it was told about that
        // file directly, so the chain says nothing new.
        if let Some(via) = &edge.via
            && reads.read_hash(via)?.is_some()
        {
            continue;
        }
        affected.push(edge.clone());
    }
    affected.sort();
    affected.dedup();
    let direct: std::collections::BTreeSet<String> = affected
        .iter()
        .filter(|edge| edge.via.is_none())
        .map(|edge| edge.path.clone())
        .collect();
    let mut chains = 0;
    // WHY a cap: a second-hop file changed with the commit far less often
    // than a direct dependent (I-044 design); a long list would bury the
    // direct ones. A file told directly needs no chain too.
    affected.retain(|edge| {
        if edge.via.is_none() {
            return true;
        }
        if direct.contains(&edge.path) || chains == MAX_CHAINS_PER_NOTICE {
            return false;
        }
        chains += 1;
        true
    });
    Ok(affected)
}

/// The most second-hop edges one notice lists.
const MAX_CHAINS_PER_NOTICE: usize = 5;

impl Runtime {
    pub(super) async fn handle_outcome(&mut self, outcome: RuntimeOutcome) {
        let task_id = outcome.task_id();
        let result = match outcome {
            RuntimeOutcome::AgentCompleted { output, run } => {
                self.record_agent_run(output.task_id, run).await;
                self.record_change_checks(output.task_id, output.change_checks)
                    .await;
                self.finish_agent(output.agent_id, LifecycleState::Completed)
                    .await;
                self.handle_agent_completed(output).await
            }
            RuntimeOutcome::AgentFailed {
                task_id,
                agent_id,
                error,
                kind,
                run,
            } => {
                self.record_agent_run(task_id, run).await;
                self.finish_agent(agent_id, LifecycleState::Failed).await;
                if self.task_state(task_id).await == Some(TaskState::Cancelled) {
                    self.remove_agents_for_task(task_id).await;
                    Ok(())
                } else {
                    self.handle_task_failure_as(task_id, Some(agent_id), error, kind)
                        .await
                }
            }
            RuntimeOutcome::SuspensionEnded { task_id } => self.resume_suspended(task_id).await,
            RuntimeOutcome::WorkflowFinished {
                task_id,
                agent_id,
                result,
                elapsed,
                changed,
            } => {
                self.committing_tasks.remove(&task_id);
                let checks = match &result {
                    Ok(
                        WorkflowResult::Committed { checks, .. }
                        | WorkflowResult::Staged { checks },
                    ) => checks.clone(),
                    Ok(WorkflowResult::ValidationFailed { results, .. }) => results.clone(),
                    Err(_) => Vec::new(),
                };
                self.record_workflow(task_id, elapsed, checks).await;
                match result {
                    Ok(WorkflowResult::Committed {
                        commit,
                        checks,
                        rebased,
                    }) => {
                        self.record_checks(task_id, checks).await;
                        // WHY: a merged file holds the merge, not the
                        // agent's bytes; staleness and stale-read notices
                        // must compare against what landed (I-036 R2).
                        let changed: Vec<ChangedFile> = changed
                            .into_iter()
                            .map(|file| {
                                rebased
                                    .iter()
                                    .find(|change| change.path == file.path)
                                    .map(ChangedFile::of)
                                    .unwrap_or(file)
                            })
                            .collect();
                        self.handle_committed(task_id, agent_id, commit, &changed)
                            .await
                    }
                    Ok(WorkflowResult::Staged { checks }) => {
                        self.record_checks(task_id, checks).await;
                        self.handle_staged(task_id, agent_id).await
                    }
                    Ok(WorkflowResult::ValidationFailed {
                        results,
                        is_fatal,
                        raised_risk,
                    }) => {
                        if let Some(risk) = raised_risk {
                            self.raise_risk(task_id, risk).await;
                        }
                        // WHY only then: what the attempt did still stands
                        // when nothing failed but its reads going stale, so
                        // its next attempt may pick up from it.
                        let failed = || results.iter().filter(|result| result.is_failed());
                        if !is_fatal
                            && failed().next().is_some()
                            && failed().all(|result| {
                                [READS_CHECK, ASSUMPTIONS_CHECK]
                                    .contains(&result.check_name.as_str())
                            })
                        {
                            self.continuing.insert(task_id);
                        }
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
                        self.record_checks(task_id, results).await;
                        self.handle_task_failure(
                            task_id,
                            Some(agent_id),
                            SystemError::Task(TaskError::ValidationFailed { reasons, is_fatal }),
                        )
                        .await
                    }
                    Err(error) => {
                        // WHY: this attempt validated nothing, so an earlier
                        // attempt's checks must not read as the latest.
                        self.task_checks.write().await.remove(&task_id);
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

    /// Record how long the agent of `task_id`'s running attempt ran and what
    /// it spent.
    async fn record_agent_run(&self, task_id: TaskId, run: AgentRun) {
        if let Some(attempt) = self
            .task_timing
            .write()
            .await
            .get_mut(&task_id)
            .and_then(TaskTiming::running)
        {
            attempt.agent = Some(run.elapsed);
            attempt.human_wait = run.human_wait;
            attempt.usage = Some(run.usage);
            attempt.questions = run.questions;
            attempt.assumptions = run.assumptions;
        }
        self.live_assumptions.write().await.remove(&task_id);
    }

    /// Record how `task_id`'s running attempt used `check_change`.
    async fn record_change_checks(&self, task_id: TaskId, used: Option<ChangeCheckUse>) {
        if let Some(attempt) = self
            .task_timing
            .write()
            .await
            .get_mut(&task_id)
            .and_then(TaskTiming::running)
        {
            attempt.change_checks = used;
        }
    }

    /// Record how long the workflow of `task_id`'s running attempt took and
    /// the checks it ran.
    async fn record_workflow(
        &self,
        task_id: TaskId,
        elapsed: Duration,
        checks: Vec<ValidationResult>,
    ) {
        if let Some(attempt) = self
            .task_timing
            .write()
            .await
            .get_mut(&task_id)
            .and_then(TaskTiming::running)
        {
            attempt.workflow = Some(elapsed);
            let runs = || checks.iter().filter_map(|check| check.run.as_ref());
            let review_tokens = runs()
                .filter_map(|run| run.model_tokens)
                .fold(0u64, u64::saturating_add);
            if review_tokens > 0 {
                let usage = attempt.usage.get_or_insert_with(Default::default);
                usage.review_tokens = review_tokens;
                usage.review_call = runs().find_map(|run| run.model_call.as_deref().cloned());
            }
            attempt.checks = checks;
        }
    }

    /// Why `task_id` may not retry when the time it has left is less than
    /// its cheapest attempt took, as a budget failure; `None` when it fits.
    async fn unfit_for_time(&self, task_id: TaskId) -> Option<SystemError> {
        let task = self.tasks.read().await.get(&task_id).cloned()?;
        let cheapest = self
            .task_timing
            .read()
            .await
            .get(&task_id)
            .and_then(|timing| cheapest_attempt_time(&timing.attempts))?;
        let left = self.remaining_task_time(&task);
        if left >= cheapest {
            return None;
        }
        warn!(
            task = %task_id,
            left_ms = left.as_millis() as u64,
            cheapest_ms = cheapest.as_millis() as u64,
            "retry refused: the budget cannot cover another attempt"
        );
        Some(SystemError::Task(TaskError::BudgetExceeded {
            kind: BudgetKind::Duration,
            limit: left.as_secs(),
            actual: cheapest.as_secs(),
        }))
    }

    /// End `task_id`'s running attempt with `outcome`.
    pub(super) async fn end_attempt(&self, task_id: TaskId, outcome: AttemptOutcome) {
        if let Some(timing) = self.task_timing.write().await.get_mut(&task_id) {
            timing.end(outcome);
        }
    }

    /// Keep `risk`, which the files a rejected change wrote raised, as
    /// `task_id`'s risk, so its next attempt (model routing, review, gate)
    /// and its status go by it. A risk never drops.
    ///
    /// WHY: the change showed where the task reaches; a retry routed by the
    /// narrower declared risk would redo it on the model meant for less.
    async fn raise_risk(&self, task_id: TaskId, risk: RiskAssessment) {
        let mut tasks = self.tasks.write().await;
        let Some(task) = tasks.get_mut(&task_id) else {
            return;
        };
        if risk.level < task.brief.risk.level || risk == task.brief.risk {
            return;
        }
        info!(
            task = %task_id,
            from = task.brief.risk.level.as_str(),
            to = risk.level.as_str(),
            "task risk raised by its rejected change"
        );
        task.brief.risk = risk;
    }

    /// Keep `checks` as `task_id`'s evidence and log the verification state
    /// they earn (ADR-0013, AO6).
    async fn record_checks(&self, task_id: TaskId, checks: Vec<ValidationResult>) {
        let verification = assess(&checks);
        info!(
            task = %task_id,
            state = %verification.state,
            failed = ?verification.failed,
            skipped = ?verification.skipped,
            "task verification"
        );
        self.task_checks.write().await.insert(task_id, checks);
    }

    async fn handle_agent_completed(&mut self, output: AgentOutput) -> Result<(), SystemError> {
        let task_id = output.task_id;
        let agent_id = output.agent_id;
        // WHY before the registry check: cancellation unregisters the agent
        // and only asks it to stop; an agent that finishes its step anyway
        // completes a task it no longer owns. That is expected, not a broken
        // invariant (which published a second, bogus `TaskFailed`).
        if self.task_state(task_id).await == Some(TaskState::Cancelled) {
            self.remove_agents_for_task(task_id).await;
            return Ok(());
        }
        let registered_task = self.running_agents.read().await.get(&agent_id).copied();
        if registered_task != Some(task_id) {
            return Err(SystemError::Internal(format!(
                "agent {agent_id} completed task {task_id}, but registry contains {registered_task:?}"
            )));
        }

        match self.task_state(task_id).await {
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
        // WHY the attempt's own: a rebase names the version it read, and
        // the commit checks what it assumed.
        let (world_version, assumptions) = self
            .task_timing
            .read()
            .await
            .get(&task.id)
            .and_then(|timing| timing.attempts.last())
            .map(|attempt| (attempt.world_version, attempt.assumptions.clone()))
            .unwrap_or_default();
        let assumptions = self
            .invalidate_by_staged(task_id, agent_id, &output.changes, assumptions)
            .await;
        let workflow_driver = self.workflow_driver.clone();
        let outcome_tx = self.outcome_tx.clone();
        self.workflow_tasks.spawn(async move {
            let started = Instant::now();
            // WHY a clock, not a plain timeout: a human answering the
            // completion gate is not the task's work, as a human steering
            // its agent is not; both stay off the deadline.
            let waits = WaitClock::default();
            let changed = output.changes.iter().map(ChangedFile::of).collect();
            let workflow = workflow_driver.complete_task(
                &task,
                agent_id,
                output.snapshot_id,
                crate::workflow::Proposed {
                    changes: output.changes,
                    reads: output.reads,
                    bases: output.bases,
                    coordinated: output.coordinated,
                    world_version,
                    assumptions,
                },
                output.reasoning,
                &waits,
            );
            let result = match waits.run_until(started + remaining, workflow).await {
                Some(result) => result,
                None => Err(SystemError::Task(TaskError::Timeout(remaining))),
            };
            if outcome_tx
                .send(RuntimeOutcome::WorkflowFinished {
                    task_id,
                    agent_id,
                    result,
                    elapsed: started.elapsed(),
                    changed,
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
        changed: &[ChangedFile],
    ) -> Result<(), SystemError> {
        // WHY before the merge: a reader that sees the task merged finds its
        // committed files too, as it finds its checks.
        self.task_committed.write().await.insert(
            task_id,
            changed
                .iter()
                .map(|file| crate::snapshot_pins::CommittedFile {
                    path: file.path.clone(),
                    hash: file.hash.clone(),
                })
                .collect(),
        );
        self.task_commits
            .write()
            .await
            .insert(task_id, commit_id.to_string());
        self.merge_task(task_id).await?;

        self.publish_event(
            Event::CommitAccepted {
                id: commit_id,
                agent: agent_id,
            },
            Some(agent_id),
            None,
        )
        .await;
        self.notify_stale_reads(StaleBy::Task(task_id), changed)
            .await;
        self.revalidate_assumptions(&StaleBy::Task(task_id)).await;
        self.publish_event(Event::TaskCompleted(task_id, Ok(())), Some(agent_id), None)
            .await;
        self.resume_parent_after(task_id).await;
        self.release_dependents(task_id).await
    }

    /// `task_id`'s change was staged for the task that started it: the task
    /// is merged as a committed one is, but nothing reached the project.
    ///
    /// WHY no `CommitAccepted` and no stale-read notices: no file changed
    /// for anyone else; the parent's own commit announces both when the
    /// change lands (I-012).
    async fn handle_staged(
        &mut self,
        task_id: TaskId,
        agent_id: AgentId,
    ) -> Result<(), SystemError> {
        // WHY before the merge: the merge ends the step's bookkeeping, and
        // its parent must hold what it assumed before it lands it (I-078).
        self.roll_up_assumptions(task_id).await;
        self.merge_task(task_id).await?;
        self.publish_event(Event::TaskCompleted(task_id, Ok(())), Some(agent_id), None)
            .await;
        self.resume_parent_after(task_id).await;
        self.release_dependents(task_id).await
    }

    /// Move `task_id` through `Passed` to `Merged` and end its attempt and
    /// its bookkeeping.
    async fn merge_task(&mut self, task_id: TaskId) -> Result<(), SystemError> {
        self.transition_task(task_id, TaskState::Passed).await?;
        self.transition_task(task_id, TaskState::Merged).await?;
        self.end_attempt(task_id, AttemptOutcome::Committed).await;
        self.scheduler.write().await.complete_task(task_id);
        self.retry_counts.write().await.remove(&task_id);
        self.task_started_at.remove(&task_id);
        self.remove_agents_for_task(task_id).await;
        Ok(())
    }

    /// Tell the agent of every other task still at work that read a file
    /// `by`'s commit changed, at a version the commit replaced, which files
    /// went stale, and which files it read depend on a changed one: in its
    /// mailbox, on its running attempt, and as [`Event::TaskStale`] (a
    /// task's commit) or [`Event::TaskStaleByChat`] (a chat turn's).
    ///
    /// WHY at once: told only by its own commit failing `reads_unchanged`,
    /// the task spends a whole attempt reasoning from what is gone.
    pub(super) async fn notify_stale_reads(&self, by: StaleBy, changed: &[ChangedFile]) {
        if changed.is_empty() {
            return;
        }
        let changed_paths: Vec<String> = changed.iter().map(|file| file.path.clone()).collect();
        let dependents = self.behavior_factory.file_dependents(&changed_paths).await;
        let readers: Vec<(AgentId, Arc<WorkspaceRepository>)> = self
            .agent_reads
            .read()
            .await
            .iter()
            .map(|(agent_id, reads)| (*agent_id, reads.clone()))
            .collect();
        for (agent_id, reads) in readers {
            let Some(task_id) = self.running_agents.read().await.get(&agent_id).copied() else {
                continue;
            };
            // WHY not a committing task: its agent is done; its own commit
            // checks its reads.
            if matches!(&by, StaleBy::Task(by_task) if *by_task == task_id)
                || self.committing_tasks.contains(&task_id)
            {
                continue;
            }
            let checked = stale_paths(&reads, changed)
                .and_then(|paths| Ok((paths, affected_reads(&reads, changed, &dependents)?)));
            let (paths, affected) = match checked {
                Ok((paths, affected)) if paths.is_empty() && affected.is_empty() => continue,
                Ok(found) => found,
                Err(error) => {
                    warn!(task = %task_id, agent = %agent_id, "stale read check failed: {error}");
                    continue;
                }
            };
            info!(
                task = %task_id,
                by = %by,
                files = ?paths,
                dependents = ?affected.iter().map(|edge| &edge.path).collect::<Vec<_>>(),
                "a commit made the task's reads stale"
            );
            let (message, event) = match &by {
                StaleBy::Task(by_task) => {
                    let stale = StaleRead {
                        by_task: *by_task,
                        paths,
                        affected,
                    };
                    if let Some(attempt) = self
                        .task_timing
                        .write()
                        .await
                        .get_mut(&task_id)
                        .and_then(TaskTiming::running)
                    {
                        attempt.stale.push(stale.clone());
                    }
                    let event = Event::TaskStale {
                        task_id,
                        agent_id,
                        by_task: *by_task,
                        paths: stale.paths.clone(),
                        affected: stale.affected.clone(),
                    };
                    (Message::StaleReads(stale), event)
                }
                StaleBy::Chat(session) => {
                    let stale = ChatStaleRead {
                        by_session: session.clone(),
                        paths,
                        affected,
                    };
                    if let Some(attempt) = self
                        .task_timing
                        .write()
                        .await
                        .get_mut(&task_id)
                        .and_then(TaskTiming::running)
                    {
                        attempt.chat_stale.push(stale.clone());
                    }
                    let event = Event::TaskStaleByChat {
                        task_id,
                        agent_id,
                        by_session: session.clone(),
                        paths: stale.paths.clone(),
                        affected: stale.affected.clone(),
                    };
                    (Message::ChatStaleReads(stale), event)
                }
            };
            if let Err(error) = self.deliver_agent_message(agent_id, message).await {
                warn!(task = %task_id, agent = %agent_id, "stale read notice not delivered: {error}");
            }
            self.publish_event(event, Some(agent_id), None).await;
        }
    }

    /// Whether `task_id`, whose attempt just failed on an unavailable
    /// provider, suspends instead of failing (ADR-0017 Decision 4).
    ///
    /// WHY a checkpoint: the next try must continue the attempt, not start
    /// over, and only a code worker that completed a turn has one. WHY not
    /// while stopping: shutdown records it interrupted instead.
    async fn may_suspend(&self, task_id: TaskId) -> bool {
        if self.stopping {
            return false;
        }
        if let Some(suspension) = self.suspensions.get(&task_id)
            && suspension.since.elapsed() >= self.suspension_limits.limit
        {
            warn!(task = %task_id, "the model provider stayed unavailable past the suspension limit; failing the task");
            return false;
        }
        let Some(store) = &self.checkpoint_store else {
            return false;
        };
        matches!(store.load(task_id).await, Ok(Some(_)))
    }

    /// Whether `task_id` left a checkpoint its next attempt can continue.
    async fn has_checkpoint(&self, task_id: TaskId) -> bool {
        match &self.checkpoint_store {
            Some(store) => matches!(store.load(task_id).await, Ok(Some(_))),
            None => false,
        }
    }

    /// Queue `task_id` again at once, its next attempt continuing from its
    /// checkpoint on the model the factory chose (`note` says which), once
    /// per task (I-053 S2).
    async fn continue_elsewhere(
        &mut self,
        task_id: TaskId,
        note: String,
    ) -> Result<(), SystemError> {
        self.end_attempt(task_id, AttemptOutcome::Retried).await;
        let agents = self.remove_agents_for_task(task_id).await;
        self.cancel_children_of(&agents).await;
        self.continuing.insert(task_id);
        let queued = {
            let mut tasks = self.tasks.write().await;
            let task = tasks.get_mut(&task_id).ok_or_else(|| {
                SystemError::Internal(format!("task {task_id} missing while re-routing"))
            })?;
            TaskStateMachine::transition(task, TaskState::Retry).map_err(SystemError::Task)?;
            TaskStateMachine::transition(task, TaskState::Queued).map_err(SystemError::Task)?;
            task.clone()
        };
        warn!(task = %task_id, %note, "continuing the attempt on another model");
        let mut scheduler = self.scheduler.write().await;
        scheduler.retry_task(task_id);
        scheduler
            .queue_registered(queued)
            .map_err(scheduler_system_error)
    }

    /// Suspend `task_id` until its next try: the attempt ends as failed on
    /// the provider (as older daemons record it), the task waits off the
    /// scheduler and off its time budget, and a timer wakes it.
    async fn suspend(&mut self, task_id: TaskId) -> Result<(), SystemError> {
        self.end_attempt(task_id, AttemptOutcome::Failed(FailureKind::Provider))
            .await;
        let now = Instant::now();
        let suspension = self.suspensions.entry(task_id).or_insert(Suspension {
            since: now,
            at: None,
        });
        suspension.at = Some(now);
        let until = suspension.since + self.suspension_limits.limit;
        self.transition_task(task_id, TaskState::Suspended).await?;
        let agents = self.remove_agents_for_task(task_id).await;
        self.cancel_children_of(&agents).await;
        self.scheduler.write().await.retry_task(task_id);
        let retry_after = self.suspension_limits.retry_after;
        let outcomes = self.outcome_tx.clone();
        self.suspension_timers.spawn(async move {
            tokio::time::sleep(retry_after).await;
            if outcomes
                .send(RuntimeOutcome::SuspensionEnded { task_id })
                .await
                .is_err()
            {
                warn!(task = %task_id, "runtime stopped before a suspended task woke");
            }
        });
        warn!(
            task = %task_id,
            retry_after_secs = retry_after.as_secs(),
            left_secs = until.saturating_duration_since(now).as_secs(),
            "the model provider is unavailable; task suspended"
        );
        Ok(())
    }

    /// Queue a suspended task again, its next attempt continuing from its
    /// checkpoint; a task cancelled meanwhile stays as it is.
    async fn resume_suspended(&mut self, task_id: TaskId) -> Result<(), SystemError> {
        if self.task_state(task_id).await != Some(TaskState::Suspended) {
            return Ok(());
        }
        // WHY: suspended time is off the task's budget, as a human's gate
        // answer is; moving its start forward keeps every later reading of
        // the budget right.
        if let Some(at) = self
            .suspensions
            .get_mut(&task_id)
            .and_then(|suspension| suspension.at.take())
            && let Some(started) = self.task_started_at.get_mut(&task_id)
        {
            *started += at.elapsed();
        }
        self.continuing.insert(task_id);
        let queued = {
            let mut tasks = self.tasks.write().await;
            let task = tasks.get_mut(&task_id).ok_or_else(|| {
                SystemError::Internal(format!("task {task_id} missing while resuming"))
            })?;
            TaskStateMachine::transition(task, TaskState::Queued).map_err(SystemError::Task)?;
            task.clone()
        };
        info!(task = %task_id, "trying a suspended task again");
        self.scheduler
            .write()
            .await
            .queue_registered(queued)
            .map_err(scheduler_system_error)
    }

    pub(super) async fn handle_task_failure(
        &mut self,
        task_id: TaskId,
        agent_id: Option<AgentId>,
        failure: SystemError,
    ) -> Result<(), SystemError> {
        self.handle_task_failure_as(task_id, agent_id, failure, None)
            .await
    }

    /// [`Self::handle_task_failure`], recording the attempt as ended by
    /// `kind` when given instead of by `failure`'s type.
    async fn handle_task_failure_as(
        &mut self,
        task_id: TaskId,
        agent_id: Option<AgentId>,
        failure: SystemError,
        kind: Option<FailureKind>,
    ) -> Result<(), SystemError> {
        let continuing = self.continuing.remove(&task_id);
        if self.task_state(task_id).await == Some(TaskState::Cancelled) {
            self.remove_agents_for_task(task_id).await;
            return Ok(());
        }
        if let SystemError::LLM(error) = &failure
            && error.is_provider_unavailable()
            && self.may_suspend(task_id).await
        {
            return self.suspend(task_id).await;
        }
        // WHY here: any other ending, or an outage past the limit, ends the
        // suspension's bookkeeping with the attempt.
        self.suspensions.remove(&task_id);
        if matches!(
            &failure,
            SystemError::LLM(koteli_shared::error::LLMError::ContextOverflow { .. })
        ) && !self.stopping
            && !self.context_rerouted.contains(&task_id)
            && self.has_checkpoint(task_id).await
        {
            let task = self.tasks.read().await.get(&task_id).cloned();
            let note = match task {
                Some(task) => self.behavior_factory.reroute_for_context(&task).await,
                None => None,
            };
            if let Some(note) = note {
                self.context_rerouted.insert(task_id);
                return self.continue_elsewhere(task_id, note).await;
            }
        }
        if let SystemError::Agent(koteli_shared::error::AgentError::Stalled(reason)) = &failure
            && !self.stopping
            && !self.stall_rerouted.contains(&task_id)
            && self.has_checkpoint(task_id).await
        {
            let task = self.tasks.read().await.get(&task_id).cloned();
            let note = match task {
                Some(task) => self.behavior_factory.reroute_for_stall(&task, reason).await,
                None => None,
            };
            if let Some(note) = note {
                self.stall_rerouted.insert(task_id);
                return self.continue_elsewhere(task_id, note).await;
            }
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

            // WHY before the count: retrying the same failure on the same
            // model rarely ends otherwise, and spends the rest of the budget
            // (I-034 design, trigger P). An escalation chain changes the
            // model, so a configured chain is used up first.
            let stalled = self
                .task_timing
                .read()
                .await
                .get(&task_id)
                .and_then(|timing| no_progress(&timing.attempts));
            if attempt > max_retries || stalled.is_some() {
                self.end_attempt(
                    task_id,
                    AttemptOutcome::Failed(kind.unwrap_or_else(|| FailureKind::of(&failure))),
                )
                .await;
                match stalled {
                    Some((earlier, last)) => warn!(
                        task = %task_id,
                        earlier,
                        last,
                        retries = max_retries,
                        "retries stopped: no progress"
                    ),
                    None => warn!(
                        task = %task_id,
                        attempts = attempt,
                        retries = max_retries,
                        "task retry budget exhausted"
                    ),
                }
                self.transition_task(task_id, TaskState::Retry).await?;
                self.transition_task(task_id, TaskState::RetryExhausted)
                    .await?;
                self.retry_counts.write().await.remove(&task_id);
                self.task_started_at.remove(&task_id);
                self.scheduler.write().await.fail_task(task_id);
                let agents = self.remove_agents_for_task(task_id).await;
                self.cancel_children_of(&agents).await;
                let terminal_error = SystemError::Task(TaskError::RetryExhausted {
                    attempts: attempt,
                    last_error: Box::new(failure),
                });
                self.publish_event(Event::TaskFailed(task_id, terminal_error), agent_id, None)
                    .await;
                self.cancel_dependents(task_id, "dependency exhausted its retry budget")
                    .await;
                self.resume_parent_after(task_id).await;
                return Ok(());
            }

            // WHY before the retry is queued: an attempt the time left
            // cannot cover would only run into the deadline after spending
            // its tokens (I-034 design, B2).
            if let Some(refusal) = self.unfit_for_time(task_id).await {
                return self
                    .fail_now(task_id, agent_id, refusal, Some(FailureKind::Budget))
                    .await;
            }
            self.end_attempt(task_id, AttemptOutcome::Retried).await;
            if continuing {
                self.continuing.insert(task_id);
            } else {
                // WHY: the next attempt starts over with the checks'
                // feedback; a stop before its first turn must not resume the
                // rejected one.
                self.discard_checkpoint(task_id).await;
            }
            info!(
                task = %task_id,
                attempt,
                retries = max_retries,
                "retrying task after validation failure"
            );
            self.retry_counts.write().await.insert(task_id, attempt);
            let asked = self.asked_during_last_attempt(task_id).await;
            let queued_task = {
                let mut tasks = self.tasks.write().await;
                let task = tasks.get_mut(&task_id).ok_or_else(|| {
                    SystemError::Internal(format!("task {task_id} missing while preparing retry"))
                })?;
                if let SystemError::Task(TaskError::ValidationFailed { reasons, .. }) = &failure
                    && !reasons.is_empty()
                {
                    // WHY in the same entry: escalation counts one entry
                    // per rejected attempt, and a continued attempt reads
                    // only the last; a human's steer must reach the retry
                    // either way (I-082 F25).
                    task.retry_feedback.push(format!(
                        "Your previous attempt failed validation:\n- {}\nFix the code and try again.{}",
                        reasons.join("\n- "),
                        asked
                    ));
                }
                TaskStateMachine::transition(task, TaskState::Retry).map_err(SystemError::Task)?;
                TaskStateMachine::transition(task, TaskState::Queued).map_err(SystemError::Task)?;
                task.clone()
            };
            let agents = self.remove_agents_for_task(task_id).await;
            self.cancel_children_of(&agents).await;
            let mut scheduler = self.scheduler.write().await;
            scheduler.retry_task(task_id);
            scheduler
                .queue_registered(queued_task)
                .map_err(scheduler_system_error)?;
            return Ok(());
        }

        self.fail_now(task_id, agent_id, failure, kind).await
    }

    /// What the human asked the attempt of `task_id` that just ended (its
    /// `ask` steers), as a paragraph for the retry's feedback; empty when
    /// nothing was asked.
    async fn asked_during_last_attempt(&self, task_id: TaskId) -> String {
        let timing = self.task_timing.read().await;
        let asked: Vec<&str> = timing
            .get(&task_id)
            .and_then(|timing| timing.attempts.last())
            .map(|attempt| {
                attempt
                    .steers
                    .iter()
                    .filter(|steer| steer.action == "ask")
                    .filter_map(|steer| steer.text.as_deref())
                    .collect()
            })
            .unwrap_or_default();
        if asked.is_empty() {
            return String::new();
        }
        format!(
            "\nWhile it ran, the human asked (this still applies):\n- {}",
            asked.join("\n- ")
        )
    }

    /// Fail `task_id` for `failure` without a retry.
    async fn fail_now(
        &mut self,
        task_id: TaskId,
        agent_id: Option<AgentId>,
        failure: SystemError,
        kind: Option<FailureKind>,
    ) -> Result<(), SystemError> {
        warn!(task = %task_id, error = %failure, "task failed");
        self.end_attempt(
            task_id,
            AttemptOutcome::Failed(kind.unwrap_or_else(|| FailureKind::of(&failure))),
        )
        .await;
        self.transition_task(task_id, TaskState::Failed).await?;
        self.retry_counts.write().await.remove(&task_id);
        self.task_started_at.remove(&task_id);
        self.scheduler.write().await.fail_task(task_id);
        let agents = self.remove_agents_for_task(task_id).await;
        self.cancel_children_of(&agents).await;
        self.publish_event(Event::TaskFailed(task_id, failure), agent_id, None)
            .await;
        self.cancel_dependents(task_id, "dependency failed").await;
        self.resume_parent_after(task_id).await;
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

    pub(super) async fn handle_invariant_failure(&mut self, task_id: TaskId, failure: SystemError) {
        error!(task = %task_id, error = %failure, "runtime invariant failure");
        // WHY internal whatever the error: the runtime, not the task, broke.
        self.end_attempt(task_id, AttemptOutcome::Failed(FailureKind::Internal))
            .await;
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
        for (agent_id, _) in &agents {
            self.finish_agent(*agent_id, LifecycleState::Failed).await;
        }
        self.publish_event(Event::TaskFailed(task_id, failure), None, None)
            .await;
        self.cancel_dependents(task_id, "runtime invariant failed")
            .await;
        self.resume_parent_after(task_id).await;
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::repository::Repository;
    use crate::runtime::tests::FixedFiles;

    fn changed(path: &str, content: Option<&[u8]>) -> ChangedFile {
        ChangedFile::of(&FileChange {
            path: path.into(),
            old_hash: None,
            new_content: content.unwrap_or_default().to_vec(),
            change_type: if content.is_some() {
                ChangeType::Modify
            } else {
                ChangeType::Delete
            },
        })
    }

    #[tokio::test]
    async fn only_files_read_at_a_version_the_commit_replaced_are_stale() {
        let base = Arc::new(FixedFiles(
            [
                ("src/a.rs".into(), b"old".to_vec()),
                ("src/b.rs".into(), b"new".to_vec()),
                ("src/c.rs".into(), b"old".to_vec()),
                ("src/empty.rs".into(), Vec::new()),
            ]
            .into(),
        ));
        let overlay = WorkspaceRepository::new(base);
        for path in ["src/a.rs", "src/b.rs", "src/c.rs", "src/empty.rs"] {
            overlay.read_file(Path::new(path)).await.unwrap();
        }

        let stale = stale_paths(
            &overlay,
            &[
                changed("src/c.rs", None),
                changed("src/empty.rs", None),
                changed("src/b.rs", Some(b"new")),
                changed("src/a.rs", Some(b"new")),
                changed("src/unread.rs", Some(b"new")),
            ],
        )
        .unwrap();

        // b.rs already holds what was committed; unread.rs was never read;
        // a deleted file is stale even when what was read of it was empty.
        assert_eq!(stale, ["src/a.rs", "src/c.rs", "src/empty.rs"]);
    }

    #[tokio::test]
    async fn a_read_file_is_affected_while_what_it_uses_changed_unseen() {
        let base = Arc::new(FixedFiles(
            [
                ("src/x.rs".into(), b"new".to_vec()),
                ("src/y.rs".into(), b"use x".to_vec()),
                ("src/z.rs".into(), b"use w".to_vec()),
                ("src/v.rs".into(), b"use x".to_vec()),
            ]
            .into(),
        ));
        let overlay = WorkspaceRepository::new(base);
        for path in ["src/y.rs", "src/z.rs", "src/v.rs"] {
            overlay.read_file(Path::new(path)).await.unwrap();
        }
        let edge = |path: &str, depends_on: &str| ReadDependency {
            path: path.into(),
            depends_on: depends_on.into(),
            line: 1,
            via: None,
        };
        let dependents = [
            edge("src/y.rs", "src/x.rs"),
            edge("src/z.rs", "src/w.rs"),
            edge("src/v.rs", "src/x.rs"),
            edge("src/unread.rs", "src/x.rs"),
            edge("src/y.rs", "src/unchanged.rs"),
        ];
        let committed = [
            changed("src/x.rs", Some(b"new")),
            changed("src/w.rs", Some(b"new")),
            changed("src/v.rs", Some(b"changed too")),
        ];

        let affected = affected_reads(&overlay, &committed, &dependents).unwrap();
        // v.rs changed itself (stale, not a dependent); unread.rs was never
        // read; unchanged.rs was not committed.
        assert_eq!(
            affected,
            [edge("src/y.rs", "src/x.rs"), edge("src/z.rs", "src/w.rs")]
        );

        // Once it has read what x.rs now holds, y.rs is no longer affected
        // by it.
        overlay.read_file(Path::new("src/x.rs")).await.unwrap();
        let affected = affected_reads(&overlay, &committed, &dependents).unwrap();
        assert_eq!(affected, [edge("src/z.rs", "src/w.rs")]);
    }

    #[tokio::test]
    async fn a_chain_reaches_a_worker_only_past_a_middle_file_it_did_not_read() {
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("src/a.rs".into(), b"new".to_vec()),
            ("src/b.rs".into(), b"use a".to_vec()),
            ("src/m.rs".into(), b"use a".to_vec()),
            ("src/c.rs".into(), b"use b".to_vec()),
            ("src/d.rs".into(), b"use m".to_vec()),
        ];
        for index in 0..7 {
            files.push((format!("src/far{index}.rs"), b"use b".to_vec()));
        }
        let overlay = WorkspaceRepository::new(Arc::new(FixedFiles(
            files
                .into_iter()
                .map(|(path, bytes)| (path.into(), bytes))
                .collect(),
        )));
        let mut read = vec!["src/c.rs", "src/d.rs", "src/m.rs"];
        let far: Vec<String> = (0..7).map(|index| format!("src/far{index}.rs")).collect();
        read.extend(far.iter().map(String::as_str));
        for path in &read {
            overlay.read_file(Path::new(path)).await.unwrap();
        }
        let edge = |path: &str, via: Option<&str>| ReadDependency {
            path: path.into(),
            depends_on: "src/a.rs".into(),
            line: 1,
            via: via.map(str::to_owned),
        };
        let mut dependents = vec![
            edge("src/m.rs", None),
            edge("src/c.rs", Some("src/b.rs")),
            // The worker read m.rs, so it was told about m.rs directly.
            edge("src/d.rs", Some("src/m.rs")),
            // A file both direct and through a chain is told once, directly.
            edge("src/m.rs", Some("src/b.rs")),
        ];
        dependents.extend(far.iter().map(|path| edge(path, Some("src/b.rs"))));
        let committed = [changed("src/a.rs", Some(b"new"))];

        let affected = affected_reads(&overlay, &committed, &dependents).unwrap();
        let chains: Vec<&str> = affected
            .iter()
            .filter(|edge| edge.via.is_some())
            .map(|edge| edge.path.as_str())
            .collect();
        assert_eq!(
            affected.iter().filter(|edge| edge.via.is_none()).count(),
            1,
            "m.rs, directly: {affected:?}"
        );
        assert_eq!(
            chains,
            [
                "src/c.rs",
                "src/far0.rs",
                "src/far1.rs",
                "src/far2.rs",
                "src/far3.rs"
            ],
            "at most five chains, by path; none through a middle file it read"
        );
    }
}
