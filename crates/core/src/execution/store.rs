//! The port through which execution snapshots are persisted (ADR-0014).

use async_trait::async_trait;
use koteli_shared::id::AgentId;

use super::snapshot::{ExecutionSnapshot, SnapshotDecodeError};

/// Durable storage for one snapshot per agent.
#[async_trait]
pub trait ExecutionStore: Send + Sync {
    /// Store `snapshot` as its agent's latest.
    ///
    /// INVARIANT: `snapshot.revision` is 0 when the agent has no snapshot and
    /// one above the stored revision otherwise; anything else is refused with
    /// [`ExecutionStoreError::StaleRevision`] and nothing is written.
    async fn save(&self, snapshot: &ExecutionSnapshot) -> Result<(), ExecutionStoreError>;

    /// The agent's latest snapshot, or `None` when it has none.
    async fn load(
        &self,
        agent_id: AgentId,
    ) -> Result<Option<ExecutionSnapshot>, ExecutionStoreError>;

    /// Every stored snapshot, with the ones that could not be read reported
    /// beside them rather than failing the whole listing.
    async fn list(&self) -> Result<StoredSnapshots, ExecutionStoreError>;

    /// Forget the agent's snapshot; removing a missing one is not an error.
    async fn remove(&self, agent_id: AgentId) -> Result<(), ExecutionStoreError>;
}

/// The result of [`ExecutionStore::list`].
#[derive(Debug, Default)]
pub struct StoredSnapshots {
    pub snapshots: Vec<ExecutionSnapshot>,
    /// WHY kept apart: one corrupt file must not block recovering every
    /// other agent, nor be skipped silently.
    pub unreadable: Vec<ExecutionStoreError>,
}

/// Why a store operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExecutionStoreError {
    #[error("snapshot for {agent_id} has revision {offered}, expected {expected}")]
    StaleRevision {
        agent_id: AgentId,
        expected: u64,
        offered: u64,
    },
    #[error("snapshot {key} cannot be used: {source}")]
    Unreadable {
        key: String,
        source: SnapshotDecodeError,
    },
    #[error("snapshot {key} belongs to {found}, not the agent it is stored for")]
    Misplaced { key: String, found: AgentId },
    #[error("execution store failed while {operation}: {reason}")]
    Io { operation: String, reason: String },
}

impl ExecutionStoreError {
    /// Trying the same operation again may succeed.
    pub fn is_retriable(&self) -> bool {
        matches!(self, ExecutionStoreError::Io { .. })
    }
}
