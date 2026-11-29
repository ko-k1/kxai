//! Runtime construction, the main command loop, and shutdown sequencing.

use super::*;

impl Runtime {
    pub fn new(
        event_bus: Arc<EventBus>,
        scheduler: Arc<RwLock<Scheduler>>,
        workflow_driver: Arc<dyn WorkflowDriver>,
        behavior_factory: Arc<dyn BehaviorFactory>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(RUNTIME_CHANNEL_CAPACITY);
        let (outcome_tx, outcome_rx) = mpsc::channel(RUNTIME_CHANNEL_CAPACITY);
        Self {
            event_bus,
            scheduler,
            workflow_driver,
            behavior_factory,
            cmd_tx,
            cmd_rx,
            outcome_tx,
            outcome_rx,
            tasks: Arc::new(RwLock::new(HashMap::new())),
            running_agents: Arc::new(RwLock::new(HashMap::new())),
            agent_authority: Arc::new(RwLock::new(HashMap::new())),
            agent_reads: Arc::new(RwLock::new(HashMap::new())),
            spawn_limits: SpawnLimits::default(),
            retry_counts: Arc::new(RwLock::new(HashMap::new())),
            task_checks: Arc::new(RwLock::new(HashMap::new())),
            task_committed: Arc::new(RwLock::new(HashMap::new())),
            task_commits: Arc::new(RwLock::new(HashMap::new())),
            task_timing: Arc::new(RwLock::new(HashMap::new())),
            live_usage: Arc::new(RwLock::new(HashMap::new())),
            live_assumptions: Arc::new(RwLock::new(HashMap::new())),
            agent_lifecycles: HashMap::new(),
            execution_store: None,
            task_store: None,
            checkpoint_store: None,
            usage_log: None,
            world_clock: None,
            assumption_world: None,
            previous: Vec::new(),
            stopping: false,
            snapshot_writer: None,
            agent_mailboxes: Arc::new(RwLock::new(HashMap::new())),
            task_started_at: HashMap::new(),
            committing_tasks: HashSet::new(),
            continuing: HashSet::new(),
            suspensions: HashMap::new(),
            context_rerouted: HashSet::new(),
            stall_rerouted: HashSet::new(),
            suspension_limits: SuspensionLimits::default(),
            suspension_timers: JoinSet::new(),
            agent_tasks: JoinSet::new(),
            workflow_tasks: JoinSet::new(),
        }
    }

    /// Try a task suspended for an unavailable provider again by `limits`
    /// instead of every 60 s for 30 minutes.
    pub fn with_suspension_limits(mut self, limits: SuspensionLimits) -> Self {
        self.suspension_limits = limits;
        self
    }

    /// Bounds spawning by `limits` instead of the defaults.
    pub fn with_spawn_limits(mut self, limits: SpawnLimits) -> Self {
        self.spawn_limits = limits;
        self
    }

    /// Save each agent's lifecycle snapshot in `store` while it runs; the
    /// snapshot is removed when the agent ends.
    pub fn with_execution_store(mut self, store: Arc<dyn ExecutionStore>) -> Self {
        self.execution_store = Some(store);
        self
    }

    /// Keep a record of each task in `store`: its state while unfinished,
    /// and its checks and timing once it ends.
    pub fn with_task_store(mut self, store: Arc<dyn TaskRecordStore>) -> Self {
        self.task_store = Some(store);
        self
    }

    /// Remove a task's worker checkpoint from `store` when the task ends,
    /// unless a daemon stop interrupted it.
    pub fn with_checkpoint_store(mut self, store: Arc<dyn CheckpointStore>) -> Self {
        self.checkpoint_store = Some(store);
        self
    }

    /// Append each finished task's usage to `log`, for measuring cost per
    /// task over more tasks than the task records keep.
    /// Record `clock`'s world version on each attempt as it starts.
    /// Revalidate running attempts' assumptions against `world` when it
    /// changes, and record their invalidations there (I-077 S3).
    pub fn with_assumption_world(
        mut self,
        world: Arc<dyn crate::assumption::AssumptionWorld>,
    ) -> Self {
        self.assumption_world = Some(world);
        self
    }

    pub fn with_world_clock(mut self, clock: Arc<dyn crate::world::WorldClock>) -> Self {
        self.world_clock = Some(clock);
        self
    }

    pub fn with_usage_log(mut self, log: Arc<dyn crate::execution::UsageLog>) -> Self {
        self.usage_log = Some(log);
        self
    }

    /// Register each task worker's overlay in `registry` while it runs, so
    /// a commit through the registry's repository pins the versions it
    /// replaces into it.
    ///
    /// WHY the same map: the overlays this runtime already tracks for
    /// stale-read notices are exactly the ones to pin, added and removed at
    /// the same points.
    pub fn with_pin_registry(mut self, registry: &crate::snapshot_pins::PinRegistry) -> Self {
        self.agent_reads = registry.overlays();
        self
    }

    /// Restore the task `records` a previous run left when the runtime
    /// starts: finished tasks as they ended, unfinished ones as failed with
    /// [`TaskError::Interrupted`].
    pub fn with_previous_tasks(mut self, records: Vec<TaskRecord>) -> Self {
        self.previous = records;
        self
    }

    pub fn handle(&self) -> RuntimeHandle {
        RuntimeHandle {
            cmd_tx: self.cmd_tx.clone(),
        }
    }

    pub fn event_bus(&self) -> &Arc<EventBus> {
        &self.event_bus
    }

    pub async fn run(&mut self) {
        info!("koteli runtime starting");
        if self.snapshot_writer.is_none()
            && (self.execution_store.is_some()
                || self.task_store.is_some()
                || self.checkpoint_store.is_some()
                || self.usage_log.is_some())
        {
            self.snapshot_writer = Some(agent_lifecycle::SnapshotWriter::start(
                self.execution_store.clone(),
                self.task_store.clone(),
                self.checkpoint_store.clone(),
                self.usage_log.clone(),
            ));
        }
        self.restore_previous().await;

        loop {
            tokio::select! {
                command = self.cmd_rx.recv() => {
                    match command {
                        Some(RuntimeCommand::SubmitTask {
                            task,
                            yielding_agent,
                            reply,
                        }) => {
                            let _ = reply.send(
                                self.handle_submit_task(*task, yielding_agent).await
                            );
                        }
                        Some(RuntimeCommand::CancelTask { task_id, reply }) => {
                            info!(task = %task_id, "cancelling task");
                            let result = self.handle_cancel_task(task_id).await;
                            if let Some(reply) = reply {
                                let _ = reply.send(result);
                            } else if let Err(error) = result {
                                warn!(task = %task_id, "internal cancellation failed: {error}");
                            }
                        }
                        Some(RuntimeCommand::Snapshot { reply }) => {
                            let _ = reply.send(self.runtime_snapshot().await);
                        }
                        Some(RuntimeCommand::SendToAgent {
                            agent_id,
                            message,
                            reply,
                        }) => {
                            let _ =
                                reply.send(self.deliver_agent_message(agent_id, *message).await);
                        }
                        Some(RuntimeCommand::ChatCommitted { session, files }) => {
                            let changed: Vec<ChangedFile> =
                                files.into_iter().map(ChangedFile::from).collect();
                            let by = StaleBy::Chat(session);
                            self.notify_stale_reads(by.clone(), &changed).await;
                            self.revalidate_assumptions(&by).await;
                        }
                        Some(RuntimeCommand::Shutdown { reply }) => {
                            info!("koteli runtime shutting down");
                            self.shutdown_runtime().await;
                            if let Some(reply) = reply {
                                let _ = reply.send(());
                            }
                            break;
                        }
                        None => {
                            info!("koteli runtime command channel closed");
                            self.shutdown_runtime().await;
                            break;
                        }
                    }
                }
                outcome = self.outcome_rx.recv() => {
                    if let Some(outcome) = outcome {
                        self.handle_outcome(outcome).await;
                    }
                }
                result = self.agent_tasks.join_next(), if !self.agent_tasks.is_empty() => {
                    if let Some(Err(error)) = result {
                        warn!("agent task join failed: {error}");
                    }
                }
                result = self.workflow_tasks.join_next(), if !self.workflow_tasks.is_empty() => {
                    if let Some(Err(error)) = result {
                        warn!("workflow task join failed: {error}");
                    }
                }
                result = self.suspension_timers.join_next(), if !self.suspension_timers.is_empty() => {
                    if let Some(Err(error)) = result {
                        warn!("suspension timer join failed: {error}");
                    }
                }
            }
        }
    }

    async fn runtime_snapshot(&self) -> RuntimeSnapshot {
        let tasks = self.tasks.read().await.clone();
        let running_agents = self.running_agents.read().await.clone();
        let agent_mailbox_count = self.agent_mailboxes.read().await.len();
        let scheduler = self.scheduler.read().await;
        // WHY after `tasks`: checks are recorded before the task's state
        // changes, so a task this snapshot shows ended has its checks here.
        let checks = self.task_checks.read().await.clone();
        let committed = self.task_committed.read().await.clone();
        let mut timing = self.task_timing.read().await.clone();
        for (task_id, tally) in self.live_assumptions.read().await.iter() {
            if let Some(attempt) = timing.get_mut(task_id).and_then(TaskTiming::running) {
                attempt.assumptions = tally.snapshot();
            }
        }
        let live_usage = self
            .live_usage
            .read()
            .await
            .iter()
            .map(|(task_id, tally)| (*task_id, tally.snapshot()))
            .collect();
        RuntimeSnapshot {
            tasks,
            running_agents,
            agent_mailbox_count,
            queued_count: scheduler.queued_count(),
            running_count: scheduler.running_count(),
            checks,
            committed,
            timing,
            live_usage,
            scores: scheduler.queued_scores(),
            waits: scheduler.waits(),
        }
    }

    pub(super) async fn deliver_agent_message(
        &self,
        agent_id: AgentId,
        message: Message,
    ) -> Result<(), RuntimeError> {
        let sender = self
            .agent_mailboxes
            .read()
            .await
            .get(&agent_id)
            .cloned()
            .ok_or(RuntimeError::AgentNotFound(agent_id))?;
        // WHY kept before the send: the mailbox takes the message.
        let steer = matches!(message, Message::Steer(_)).then(|| message.clone());
        sender.try_send(message).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => RuntimeError::AgentMailboxFull(agent_id),
            mpsc::error::TrySendError::Closed(_) => RuntimeError::AgentMailboxClosed(agent_id),
        })?;
        if let Some(steer) = steer {
            self.record_steer(agent_id, &steer).await;
        }
        Ok(())
    }

    async fn signal_agent_shutdown(&self) {
        let mailboxes: Vec<_> = self
            .agent_mailboxes
            .read()
            .await
            .iter()
            .map(|(agent_id, sender)| (*agent_id, sender.clone()))
            .collect();
        for (agent_id, sender) in mailboxes {
            if let Err(error) = sender.try_send(Message::Shutdown) {
                warn!(agent = %agent_id, "failed to deliver runtime shutdown: {error}");
            }
        }
    }

    async fn shutdown_runtime(&mut self) {
        // WHY first: a suspended task waits on a timer, not an agent; the
        // stop below records it interrupted like any unfinished task.
        self.suspension_timers.shutdown().await;
        self.signal_agent_shutdown().await;

        let graceful_agents = async {
            while let Some(result) = self.agent_tasks.join_next().await {
                if let Err(error) = result {
                    warn!("agent task join failed during shutdown: {error}");
                }
            }
        };
        if tokio::time::timeout(Duration::from_millis(250), graceful_agents)
            .await
            .is_err()
        {
            self.agent_tasks.shutdown().await;
        }
        // WHY: workflow tasks may be mid-commit (they are in
        // `committing_tasks`, which cancellation refuses to touch). Let the
        // driver finish in-flight commits before aborting; aborting a task
        // that is still validating is safe because validation writes nothing.
        self.workflow_driver.quiesce().await;
        self.workflow_tasks.shutdown().await;

        let cancellable: Vec<_> = self
            .tasks
            .read()
            .await
            .values()
            .filter(|task| task.state.can_transition_to(TaskState::Cancelled))
            .map(|task| task.id)
            .collect();
        self.stopping = true;
        for task_id in cancellable {
            self.record_interrupted(task_id).await;
            if let Err(error) = self.transition_task(task_id, TaskState::Cancelled).await {
                error!(task = %task_id, "failed to cancel task during shutdown: {error}");
                continue;
            }
            self.scheduler.write().await.cancel_task(task_id);
            self.publish_event(
                Event::TaskFailed(task_id, SystemError::Task(TaskError::Cancelled { task_id })),
                None,
                None,
            )
            .await;
        }

        self.shutdown_lifecycles().await;
        self.running_agents.write().await.clear();
        self.agent_authority.write().await.clear();
        self.agent_reads.write().await.clear();
        self.agent_mailboxes.write().await.clear();
        self.live_usage.write().await.clear();
        self.live_assumptions.write().await.clear();
        self.retry_counts.write().await.clear();
        self.task_started_at.clear();
        self.committing_tasks.clear();
    }

    pub(super) fn signal_shutdown_to(agents: &[(AgentId, mpsc::Sender<Message>)]) {
        for (agent_id, sender) in agents {
            if let Err(error) = sender.try_send(Message::Shutdown) {
                warn!(agent = %agent_id, "failed to deliver task shutdown: {error}");
            }
        }
    }
}
