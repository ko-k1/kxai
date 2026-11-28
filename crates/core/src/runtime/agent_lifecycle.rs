//! Each running agent's lifecycle (ADR-0014): the runtime moves it where
//! execution really changes, publishes every move, and saves a snapshot of
//! it through the optional execution store.

use koteli_shared::lifecycle::LifecycleState;

use super::*;
use crate::execution::{
    CheckpointStore, ExecutionSnapshot, ExecutionStore, Lifecycle, TaskRecord, TaskRecordStore,
    TransitionCause, UsageLog, UsageRecord,
};

/// Snapshots waiting for the writer task; when full, the runtime waits
/// rather than drop a durable write.
const SNAPSHOT_CHANNEL_CAPACITY: usize = 256;

/// One agent the runtime tracks.
pub(super) struct TrackedAgent {
    task_id: TaskId,
    lifecycle: Lifecycle,
}

pub(super) enum SnapshotCommand {
    Save(Box<ExecutionSnapshot>),
    Remove(AgentId),
    SaveTask(Box<TaskRecord>),
    RemoveTask(TaskId),
    RemoveCheckpoint(TaskId),
    AppendUsage(Box<UsageRecord>),
}

/// The task that writes snapshots and task records, so a slow disk never
/// stalls the runtime.
pub(super) struct SnapshotWriter {
    tx: mpsc::Sender<SnapshotCommand>,
    task: tokio::task::JoinHandle<()>,
}

impl SnapshotWriter {
    pub(super) fn start(
        snapshots: Option<Arc<dyn ExecutionStore>>,
        tasks: Option<Arc<dyn TaskRecordStore>>,
        checkpoints: Option<Arc<dyn CheckpointStore>>,
        usage: Option<Arc<dyn UsageLog>>,
    ) -> Self {
        let (tx, rx) = mpsc::channel(SNAPSHOT_CHANNEL_CAPACITY);
        Self {
            tx,
            task: tokio::spawn(write_snapshots(snapshots, tasks, checkpoints, usage, rx)),
        }
    }

    /// Queue `command`, waiting for room rather than dropping a durable
    /// write.
    pub(super) async fn send(&self, command: SnapshotCommand) {
        if self.tx.send(command).await.is_err() {
            warn!("the snapshot writer stopped before a durable write");
        }
    }

    /// Write everything queued, then stop.
    pub(super) async fn finish(self) {
        drop(self.tx);
        if let Err(error) = self.task.await {
            warn!("snapshot writer join failed: {error}");
        }
    }
}

/// WHY the writer numbers revisions: it alone knows which saves landed, so
/// a failed save is retried at the same revision instead of desynchronising
/// the store's revision check.
async fn write_snapshots(
    snapshots: Option<Arc<dyn ExecutionStore>>,
    tasks: Option<Arc<dyn TaskRecordStore>>,
    checkpoints: Option<Arc<dyn CheckpointStore>>,
    usage: Option<Arc<dyn UsageLog>>,
    mut rx: mpsc::Receiver<SnapshotCommand>,
) {
    let mut saved: HashMap<AgentId, u64> = HashMap::new();
    while let Some(command) = rx.recv().await {
        if let SnapshotCommand::AppendUsage(record) = command {
            if let Some(usage) = &usage
                && let Err(error) = usage.append(&record).await
            {
                error!(task = %record.task_id, %error, "task usage not logged");
            }
            continue;
        }
        if let SnapshotCommand::RemoveCheckpoint(task_id) = command {
            if let Some(checkpoints) = &checkpoints
                && let Err(error) = checkpoints.remove(task_id).await
            {
                error!(task = %task_id, %error, "worker checkpoint not removed");
            }
            continue;
        }
        match (command, &snapshots, &tasks) {
            (SnapshotCommand::SaveTask(record), _, Some(tasks)) => {
                if let Err(error) = tasks.save(&record).await {
                    error!(task = %record.task.id, %error, "task record not saved");
                }
            }
            (SnapshotCommand::RemoveTask(task_id), _, Some(tasks)) => {
                if let Err(error) = tasks.remove(task_id).await {
                    error!(task = %task_id, %error, "task record not removed");
                }
            }
            (SnapshotCommand::Save(mut snapshot), Some(store), _) => {
                let agent_id = snapshot.agent_id;
                snapshot.revision = saved.get(&agent_id).map_or(0, |last| last + 1);
                match store.save(&snapshot).await {
                    Ok(()) => {
                        saved.insert(agent_id, snapshot.revision);
                    }
                    Err(error) => {
                        error!(agent = %agent_id, %error, "execution snapshot not saved");
                    }
                }
            }
            (SnapshotCommand::Remove(agent_id), Some(store), _) => {
                saved.remove(&agent_id);
                if let Err(error) = store.remove(agent_id).await {
                    error!(agent = %agent_id, %error, "execution snapshot not removed");
                }
            }
            // WHY ignored: the runtime keeps no such store.
            _ => {}
        }
    }
}

impl Runtime {
    /// Start tracking `agent_id` for `task_id` and move it to running.
    pub(super) async fn track_agent(&mut self, agent_id: AgentId, task_id: TaskId) {
        self.agent_lifecycles.insert(
            agent_id,
            TrackedAgent {
                task_id,
                lifecycle: Lifecycle::new(),
            },
        );
        self.advance_agent(agent_id, LifecycleState::Ready).await;
        self.advance_agent(agent_id, LifecycleState::Running).await;
    }

    /// The tracked state of `agent_id`, if the runtime tracks it.
    pub(super) fn agent_state(&self, agent_id: AgentId) -> Option<LifecycleState> {
        self.agent_lifecycles
            .get(&agent_id)
            .map(|tracked| tracked.lifecycle.state())
    }

    /// End `agent_id`'s tracking with `end` (`completed`, `failed`, or
    /// `cancelled`).
    ///
    /// WHY through `running`: the lifecycle has no edge from `waiting` to
    /// `completed` or `failed`; an agent that ends while waiting first stops
    /// waiting.
    pub(super) async fn finish_agent(&mut self, agent_id: AgentId, end: LifecycleState) {
        if end != LifecycleState::Cancelled
            && self.agent_state(agent_id) == Some(LifecycleState::Waiting)
        {
            self.advance_agent(agent_id, LifecycleState::Running).await;
        }
        self.advance_agent(agent_id, end).await;
    }

    /// Move `agent_id` to `to`, publish the move, and save or remove its
    /// snapshot. A refused move is logged and changes nothing.
    pub(super) async fn advance_agent(&mut self, agent_id: AgentId, to: LifecycleState) {
        let Some(tracked) = self.agent_lifecycles.get_mut(&agent_id) else {
            return;
        };
        let from = tracked.lifecycle.state();
        if from == to {
            return;
        }
        if let Err(error) = tracked.lifecycle.transition(to, TransitionCause::Execution) {
            error!(agent = %agent_id, %error, "runtime refused a lifecycle move");
            return;
        }
        let task_id = tracked.task_id;
        // WHY a failed agent ends here too: a retry runs a new agent, so
        // nothing in this runtime recovers this one.
        let ended = to.is_terminal() || to == LifecycleState::Failed;
        if ended {
            self.agent_lifecycles.remove(&agent_id);
        }
        // WHY kept when the daemon's stop cancels it: the snapshot a stop
        // leaves is what the next start resumes (ADR-0017), as the stop keeps
        // the task's record for it.
        let stopped = to == LifecycleState::Cancelled && self.stopping;
        if let Some(writer) = &self.snapshot_writer
            && !stopped
        {
            let command = if ended {
                SnapshotCommand::Remove(agent_id)
            } else {
                SnapshotCommand::Save(Box::new(ExecutionSnapshot::new(agent_id, task_id, to)))
            };
            if writer.tx.send(command).await.is_err() {
                warn!(agent = %agent_id, "snapshot writer stopped before a lifecycle move");
            }
        }
        self.publish_event(
            Event::AgentLifecycleChanged {
                id: agent_id,
                task_id,
                from,
                to,
            },
            Some(agent_id),
            None,
        )
        .await;
    }

    /// After `task_id` ended, let the agent that submitted it run again when
    /// none of its children is left unfinished.
    pub(super) async fn resume_parent_after(&mut self, task_id: TaskId) {
        let Some(parent) = self
            .tasks
            .read()
            .await
            .get(&task_id)
            .and_then(|task| task.owner)
        else {
            return;
        };
        if self.agent_state(parent) != Some(LifecycleState::Waiting) {
            return;
        }
        let unfinished = self
            .tasks
            .read()
            .await
            .values()
            .any(|task| task.owner == Some(parent) && !task.state.is_terminal());
        if !unfinished {
            self.advance_agent(parent, LifecycleState::Running).await;
        }
    }

    /// Cancel every tracked agent and write out the remaining snapshots.
    pub(super) async fn shutdown_lifecycles(&mut self) {
        let agents: Vec<AgentId> = self.agent_lifecycles.keys().copied().collect();
        for agent_id in agents {
            self.finish_agent(agent_id, LifecycleState::Cancelled).await;
        }
        if let Some(writer) = self.snapshot_writer.take() {
            writer.finish().await;
        }
    }
}
