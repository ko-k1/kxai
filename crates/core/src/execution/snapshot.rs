//! Execution snapshots: what it takes to rebuild an agent execution without
//! process memory (ADR-0014).
//!
//! A snapshot holds execution state only. Conversation, cognitive, and world
//! state belong to other owners and appear here as references, never copies.

use chrono::{DateTime, Utc};
use koteli_shared::id::{AgentId, TaskId};
use serde::{Deserialize, Serialize};

use super::lifecycle::LifecycleState;

/// The snapshot schema this build writes and the only one it reads.
pub const SNAPSHOT_VERSION: u32 = 1;

/// The persisted execution state of one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionSnapshot {
    /// Always [`SNAPSHOT_VERSION`] for snapshots this build writes.
    pub snapshot_version: u32,
    /// The store revision; each save must be exactly one above the last.
    pub revision: u64,
    pub agent_id: AgentId,
    pub task_id: TaskId,
    pub lifecycle_state: LifecycleState,
    /// How many committed turns the agent's conversation had.
    pub conversation_revision: u64,
    /// The revision of the permissions the agent was granted.
    pub permission_revision: u64,
    /// Opaque id of the last input the agent fully processed.
    pub last_processed_message_id: Option<String>,
    pub cognitive_state_ref: Option<StateRef>,
    pub world_state_ref: Option<StateRef>,
    /// External operations dispatched and not yet committed to the agent.
    pub pending_operations: Vec<PendingOperation>,
    pub created_at: DateTime<Utc>,
}

impl ExecutionSnapshot {
    /// A first snapshot (revision 0) for `agent_id` at `lifecycle_state`.
    pub fn new(agent_id: AgentId, task_id: TaskId, lifecycle_state: LifecycleState) -> Self {
        Self {
            snapshot_version: SNAPSHOT_VERSION,
            revision: 0,
            agent_id,
            task_id,
            lifecycle_state,
            conversation_revision: 0,
            permission_revision: 0,
            last_processed_message_id: None,
            cognitive_state_ref: None,
            world_state_ref: None,
            pending_operations: Vec::new(),
            created_at: Utc::now(),
        }
    }

    /// Decode a stored snapshot, refusing any schema but [`SNAPSHOT_VERSION`].
    ///
    /// WHY the version is read before the body: a newer schema may change a
    /// field's meaning while keeping its name, so decoding it as version 1
    /// could succeed and resume an agent from misread state.
    pub fn decode(bytes: &[u8]) -> Result<Self, SnapshotDecodeError> {
        #[derive(Deserialize)]
        struct Version {
            snapshot_version: u32,
        }
        let version: Version = serde_json::from_slice(bytes)
            .map_err(|error| SnapshotDecodeError::Malformed(error.to_string()))?;
        if version.snapshot_version != SNAPSHOT_VERSION {
            return Err(SnapshotDecodeError::UnsupportedVersion(
                version.snapshot_version,
            ));
        }
        serde_json::from_slice(bytes)
            .map_err(|error| SnapshotDecodeError::Malformed(error.to_string()))
    }

    /// Encode for storage.
    pub fn encode(&self) -> Result<Vec<u8>, SnapshotDecodeError> {
        serde_json::to_vec_pretty(self)
            .map_err(|error| SnapshotDecodeError::Malformed(error.to_string()))
    }
}

/// A stored snapshot that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SnapshotDecodeError {
    #[error("execution snapshot version {0} is not supported (expected {SNAPSHOT_VERSION})")]
    UnsupportedVersion(u32),
    #[error("execution snapshot is malformed: {0}")]
    Malformed(String),
}

/// A versioned reference to state another layer owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateRef {
    pub id: String,
    pub revision: u64,
}

/// One external operation an agent dispatched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingOperation {
    /// The tool call id the model gave the operation.
    pub operation_id: String,
    pub tool_name: String,
    pub status: OperationStatus,
}

/// How far an external operation is known to have got.
///
/// WHY so many steps: a tool can finish while its answer is lost. Recovery
/// may repeat only an operation known never to have been dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    NotDispatched,
    /// Sent, with no acknowledgement known.
    AcknowledgementUnknown,
    Acknowledged,
    Executing,
    Completed,
    ResultReceived,
    ResultCommitted,
}

impl OperationStatus {
    /// Running the operation again cannot duplicate an effect.
    pub fn safe_to_dispatch(self) -> bool {
        matches!(self, OperationStatus::NotDispatched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ExecutionSnapshot {
        let mut snapshot =
            ExecutionSnapshot::new(AgentId::new(), TaskId::new(), LifecycleState::Suspended);
        snapshot.revision = 3;
        snapshot.conversation_revision = 42;
        snapshot.permission_revision = 2;
        snapshot.last_processed_message_id = Some("msg-7".into());
        snapshot.world_state_ref = Some(StateRef {
            id: "tree-abc".into(),
            revision: 9,
        });
        snapshot.pending_operations = vec![PendingOperation {
            operation_id: "call_1".into(),
            tool_name: "bash".into(),
            status: OperationStatus::AcknowledgementUnknown,
        }];
        snapshot
    }

    #[test]
    fn a_snapshot_round_trips() {
        let snapshot = sample();
        let decoded = ExecutionSnapshot::decode(&snapshot.encode().unwrap()).unwrap();
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn another_schema_version_is_refused() {
        let mut value = serde_json::to_value(sample()).unwrap();
        value["snapshot_version"] = 2.into();
        let error = ExecutionSnapshot::decode(&serde_json::to_vec(&value).unwrap()).unwrap_err();
        assert_eq!(error, SnapshotDecodeError::UnsupportedVersion(2));
    }

    #[test]
    fn unknown_fields_are_refused() {
        let mut value = serde_json::to_value(sample()).unwrap();
        value["extra"] = true.into();
        let error = ExecutionSnapshot::decode(&serde_json::to_vec(&value).unwrap()).unwrap_err();
        assert!(
            matches!(error, SnapshotDecodeError::Malformed(_)),
            "{error:?}"
        );
    }

    #[test]
    fn a_torn_file_is_malformed() {
        let bytes = sample().encode().unwrap();
        let error = ExecutionSnapshot::decode(&bytes[..bytes.len() / 2]).unwrap_err();
        assert!(
            matches!(error, SnapshotDecodeError::Malformed(_)),
            "{error:?}"
        );
    }

    #[test]
    fn field_names_are_pinned() {
        let value = serde_json::to_value(sample()).unwrap();
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "agent_id",
                "cognitive_state_ref",
                "conversation_revision",
                "created_at",
                "last_processed_message_id",
                "lifecycle_state",
                "pending_operations",
                "permission_revision",
                "revision",
                "snapshot_version",
                "task_id",
                "world_state_ref",
            ]
        );
        assert_eq!(
            value["pending_operations"][0]["status"],
            "acknowledgement_unknown"
        );
    }

    #[test]
    fn only_undispatched_operations_may_be_dispatched_again() {
        use OperationStatus::*;
        for status in [
            NotDispatched,
            AcknowledgementUnknown,
            Acknowledged,
            Executing,
            Completed,
            ResultReceived,
            ResultCommitted,
        ] {
            assert_eq!(
                status.safe_to_dispatch(),
                status == NotDispatched,
                "{status:?}"
            );
        }
    }
}
