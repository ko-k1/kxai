use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::SystemError;
use crate::id::{AgentId, CommitId, EventId, InterfaceId, ResourceId, SnapshotId, TaskId, TraitId};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Event {
    TaskCreated(TaskId),
    TaskStarted(TaskId),
    TaskCompleted(TaskId, Result<(), SystemError>),
    TaskFailed(TaskId, SystemError),
    TaskBlocked(TaskId, Vec<TaskId>),

    AgentSpawned(AgentId),
    AgentReady(AgentId),
    AgentCompleted(AgentId),
    AgentFailed(AgentId, crate::error::AgentError),

    AIThinkStarted {
        agent_id: AgentId,
        task_id: TaskId,
        model: String,
    },
    AIThinkCompleted {
        agent_id: AgentId,
        task_id: TaskId,
        token_usage: u64,
        latency_ms: u64,
        model: String,
    },

    SnapshotCreated(RepoSnapshot),
    ChangeProposed(ChangeProposal),
    CommitAccepted {
        id: CommitId,
        agent: AgentId,
    },
    CommitRejected {
        id: CommitId,
        error: crate::error::RepoError,
    },
    RollbackInitiated(RepoSnapshot),

    BuildStarted(String),
    BuildFailed(String, crate::error::BuildError),
    BuildPassed(String),
    TestPassed(String),
    TestFailed(String, crate::error::BuildError),

    SchemaChanged(TraitId),
    InterfaceChanged(InterfaceId),
    OwnershipChanged(ResourceId),

    LockAcquired(ResourceId, AgentId),
    LockReleased(ResourceId),
    ConflictDetected(Conflict),
    ResourceWarning(crate::error::ResourceError),
    Tick,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSnapshot {
    pub id: SnapshotId,
    pub parent: Option<SnapshotId>,
    pub files: std::collections::HashMap<String, FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeProposal {
    pub id: crate::id::ProposalId,
    pub task_id: TaskId,
    pub agent_id: AgentId,
    pub based_on_snapshot: SnapshotId,
    pub changes: Vec<FileChange>,
    pub reasoning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub old_hash: Option<String>,
    pub new_content: Vec<u8>,
    pub change_type: ChangeType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeType {
    Create,
    Modify,
    Delete,
    Rename,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conflict {
    pub resource: ResourceId,
    pub agents: Vec<AgentId>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub id: EventId,
    pub timestamp: DateTime<Utc>,
    pub agent_id: Option<AgentId>,
    pub event: Event,
    pub reasoning: Option<String>,
    pub parent_id: Option<EventId>,
}
