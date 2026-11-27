//! Peer daemons (I-059 S2): one node asking another to run a coding task.

use serde::{Deserialize, Serialize};

/// What a peer asks: a coding task, as a chat agent would delegate it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerTaskBody {
    pub description: String,
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criteria: Vec<String>,
}

/// Parameters of `peer.run_task`: a signed request (its JSON) whose body is
/// a [`PeerTaskBody`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRunTaskParams {
    pub request: serde_json::Value,
}

/// The result of `peer.run_task` and `peer.delegate`: the task the peer ran
/// and its delegation report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerTaskResult {
    /// The peer's task id, when the report names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// Whether the delegation ended without an error.
    pub succeeded: bool,
    pub report: String,
    /// The node that ran it.
    pub node: String,
}

/// What `peer.events` returns: the journal records about the asker's tasks
/// from a cursor (I-059 S3).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PeerEventsResult {
    pub records: Vec<koteli_shared::event::EventRecord>,
    pub next_cursor: u64,
}

/// Parameters of `peer.task_of` and `peer.events_of`: read from the paired
/// peer `peer` (I-059 S3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerReadParams {
    pub peer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default)]
    pub cursor: u64,
}

/// Parameters of `peer.delegate`: ask the paired peer `peer` to run `body`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerDelegateParams {
    pub peer: String,
    pub body: PeerTaskBody,
    /// The idempotency key the peer is asked with; a fresh one when absent
    /// (I-059 S4a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_shape_is_pinned() {
        let params = PeerDelegateParams {
            peer: "b".into(),
            body: PeerTaskBody {
                description: "add sub".into(),
                targets: vec!["src/lib.rs".into()],
                criteria: Vec::new(),
            },
            idempotency_key: None,
        };
        assert_eq!(
            serde_json::to_value(&params).unwrap(),
            serde_json::json!({"peer": "b", "body": {"description": "add sub", "targets": ["src/lib.rs"]}})
        );
        let result = PeerTaskResult {
            task_id: Some("task-1".into()),
            succeeded: true,
            report: "merged".into(),
            node: "node-b".into(),
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::json!({"task_id": "task-1", "succeeded": true, "report": "merged", "node": "node-b"})
        );
    }
}
