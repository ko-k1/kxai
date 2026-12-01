//! Dispatching ready tasks onto agents and reclaiming agent slots.

use super::*;
use crate::agent::BudgetRefusal;

impl Runtime {
    pub(super) async fn dispatch_pending(&mut self) {
        loop {
            let task = self.scheduler.write().await.schedule_next();
            let Some(task) = task else {
                let waits = self.scheduler.write().await.take_new_write_waits();
                for (waiting, writer) in waits {
                    info!(task = %waiting, writer = %writer, "task waits for an overlapping writer");
                    self.publish_event(Event::TaskBlocked(waiting, vec![writer]), None, None)
                        .await;
                }
                // WHY failed, not left: a cycle never clears by itself, and
                // every task in it would wait for ever (I-057 S4).
                let deadlocks = self.scheduler.write().await.take_deadlocks();
                for (task_id, cycle) in deadlocks {
                    let mut chain: Vec<String> = cycle.iter().map(ToString::to_string).collect();
                    chain.push(cycle[0].to_string());
                    let reason = format!("deadlock: {}", chain.join(" waits on "));
                    error!(task = %task_id, %reason, "breaking a wait cycle");
                    self.handle_invariant_failure(task_id, SystemError::Internal(reason))
                        .await;
                }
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
        // WHY zero for a creation time ahead of this clock: the wait is
        // a measurement, and a skewed clock must not invent one.
        let queued = (Utc::now() - task.created_at)
            .to_std()
            .unwrap_or(Duration::ZERO);
        self.task_timing
            .write()
            .await
            .entry(task_id)
            .or_default()
            .begin_attempt(
                queued,
                self.world_clock.as_ref().map(|clock| clock.version()),
            );

        let continuing = self.continuing.remove(&task_id);
        let mut mailbox = Mailbox::new(agent_id);
        let assumptions = self.attempt_assumptions(task_id, continuing).await;
        mailbox.set_assumptions(assumptions.clone());
        self.live_assumptions
            .write()
            .await
            .insert(task_id, assumptions.clone());
        self.running_agents.write().await.insert(agent_id, task_id);
        self.live_usage
            .write()
            .await
            .insert(task_id, mailbox.usage());
        self.track_agent(agent_id, task_id).await;
        self.agent_mailboxes
            .write()
            .await
            .insert(agent_id, mailbox.sender());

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
        let behavior_factory = self.behavior_factory.clone();
        let agent_authority = self.agent_authority.clone();
        let agent_reads = self.agent_reads.clone();
        let running_agents = self.running_agents.clone();
        let assumption_world = self.assumption_world.clone();
        let task_timing = self.task_timing.clone();
        let world_clock = self.world_clock.clone();
        let remaining = self.remaining_task_time(&task);
        // WHY create inside the agent's task: creation awaits provider
        // resolution and a code-map refresh. Awaited here, it held the
        // runtime's only task, so every ready task stalled cancel, snapshot
        // and submit in turn; failures still arrive as ordinary outcomes.
        self.agent_tasks.spawn(async move {
            let started = Instant::now();
            let deadline = started + remaining;
            // Time the agent spends waiting for a human (steering) does not
            // count against its deadline.
            let wait_clock = mailbox.wait_clock();
            let usage = mailbox.usage();
            // WHY a shared tally, not the output: a failed or timed-out
            // attempt has no output, and what it asked must still show.
            let questions = mailbox.questions();
            let run = || AgentRun {
                elapsed: started.elapsed(),
                human_wait: wait_clock.waited(),
                usage: usage.snapshot(),
                questions: questions.snapshot(),
                assumptions: assumptions.snapshot(),
            };
            let timed_out = || RuntimeOutcome::AgentFailed {
                task_id,
                agent_id,
                error: SystemError::Task(TaskError::Timeout(remaining)),
                kind: None,
                run: run(),
            };
            let created = async {
                if continuing {
                    behavior_factory.continue_behavior(&task, agent_id).await
                } else {
                    behavior_factory.create_behavior(&task, agent_id).await
                }
            };
            let outcome = match tokio::time::timeout_at(deadline, created).await {
                Err(_) => timed_out(),
                Ok(Err(error)) => RuntimeOutcome::AgentFailed {
                    task_id,
                    agent_id,
                    kind: error
                        .downcast_ref::<BudgetRefusal>()
                        .map(|_| FailureKind::Budget),
                    error: SystemError::Agent(AgentError::SpawnFailed(format!(
                        "behavior creation failed: {error}"
                    ))),
                    run: run(),
                },
                Ok(Ok(behavior)) => {
                    // WHY before executing: the agent submits children only
                    // while it executes, so its authority is in place first.
                    if let Some(authority) = behavior.authority() {
                        info!(
                            task = %task_id,
                            agent = %agent_id,
                            role = authority.role.as_str(),
                            grants = %authority
                                .grants
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(" "),
                            "authority granted"
                        );
                        // INVARIANT: removal takes `running_agents` and then
                        // this map, one at a time; checking under this map's
                        // lock keeps a cancelled agent's authority out.
                        let mut registered = agent_authority.write().await;
                        if running_agents.read().await.contains_key(&agent_id) {
                            registered.insert(agent_id, authority.clone());
                        }
                    }
                    // WHY under the same check: a cancelled agent's reads
                    // must not draw notices for a task that is gone.
                    if let Some(reads) = behavior.read_log() {
                        let mut registered = agent_reads.write().await;
                        if running_agents.read().await.contains_key(&agent_id) {
                            registered.insert(agent_id, reads);
                        }
                    }
                    // WHY re-read after creation: the factory observed edits
                    // made outside koteli to the task's files, each a new
                    // world version, and the worker reads them; the version
                    // stamped at dispatch predates them (I-082 F17), and
                    // the attempt proposes with this one.
                    if let Some(clock) = &world_clock
                        && let Some(attempt) = task_timing
                            .write()
                            .await
                            .get_mut(&task_id)
                            .and_then(TaskTiming::running)
                    {
                        attempt.world_version = Some(clock.version());
                    }
                    // WHY after creation: the factory observed edits made
                    // outside koteli to the task's files there, so a kept
                    // assumption those or an earlier commit changed is told
                    // before the first turn (design decision 4).
                    if let Some(world) = &assumption_world {
                        super::assumptions::revalidate(
                            world.as_ref(),
                            &assumptions,
                            None,
                            super::assumptions::Recipient {
                                task_id,
                                agent_id,
                                mailbox: &mailbox.sender(),
                                bus: &event_bus,
                            },
                        )
                        .await;
                    }
                    let execution = behavior.execute(&mut mailbox, &event_bus);
                    match wait_clock.run_until(deadline, execution).await {
                        Some(Ok(output)) => RuntimeOutcome::AgentCompleted { output, run: run() },
                        Some(Err(error)) => RuntimeOutcome::AgentFailed {
                            task_id,
                            agent_id,
                            error,
                            kind: None,
                            run: run(),
                        },
                        None => timed_out(),
                    }
                }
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

    /// The tally `task_id`'s attempt, just begun, states its assumptions in:
    /// numbered on from its earlier attempts', and holding the open ones of
    /// the attempt before when it continues that attempt (`continuing`) or
    /// that attempt was interrupted by a daemon stop (design decision 3).
    ///
    /// WHY an interrupted one too: the worker resumes from its checkpoint,
    /// so it still relies on what it stated before the stop.
    async fn attempt_assumptions(
        &self,
        task_id: TaskId,
        continuing: bool,
    ) -> crate::assumption::AssumptionTally {
        let timing = self.task_timing.read().await;
        let earlier =
            timing
                .get(&task_id)
                .map_or(&[][..], |timing| match timing.attempts.split_last() {
                    Some((_, earlier)) => earlier,
                    None => &[][..],
                });
        let numbered = earlier
            .iter()
            .map(|attempt| crate::assumption::highest_number(&attempt.assumptions))
            .max()
            .unwrap_or(0);
        match earlier.last() {
            Some(before)
                if continuing
                    || before.outcome == AttemptOutcome::Failed(FailureKind::Interrupted) =>
            {
                crate::assumption::AssumptionTally::continuing(
                    task_id,
                    numbered,
                    &before.assumptions,
                )
            }
            _ => {
                let handoff = self
                    .tasks
                    .read()
                    .await
                    .get(&task_id)
                    .and_then(|task| task.brief.handoff.clone());
                crate::assumption::AssumptionTally::handed(task_id, numbered, handoff.as_ref())
            }
        }
    }

    pub(super) async fn remove_agents_for_task(
        &self,
        task_id: TaskId,
    ) -> Vec<(AgentId, mpsc::Sender<Message>)> {
        self.live_assumptions.write().await.remove(&task_id);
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
        self.live_usage.write().await.remove(&task_id);
        // WHY here: an agent's authority ends with it, so a late child of a
        // finished or cancelled agent finds nothing to admit it.
        {
            let mut authority = self.agent_authority.write().await;
            for agent_id in &agent_ids {
                authority.remove(agent_id);
            }
        }
        {
            let mut reads = self.agent_reads.write().await;
            for agent_id in &agent_ids {
                reads.remove(agent_id);
            }
        }
        let mut mailboxes = self.agent_mailboxes.write().await;
        agent_ids
            .into_iter()
            .filter_map(|agent_id| mailboxes.remove(&agent_id).map(|sender| (agent_id, sender)))
            .collect()
    }
}
