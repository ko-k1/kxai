//! Agent request and result DTOs.

use serde::{Deserialize, Serialize};

/// Parameters for an operation targeting one running agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIdParams {
    pub agent_id: String,
}

/// Result returned after a running agent's owning task is cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentKilledResult {
    pub killed: String,
    pub task_id: String,
}

/// Parameters for steering one running worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSteerParams {
    pub agent_id: String,
    /// What to do, tagged by `action`: `ask` (with `text`), `interrupt`,
    /// `take_control`, `release`, `approve` (with `call_id`), or `deny`
    /// (with `call_id` and an optional `reason`).
    pub steer: koteli_shared::message::AgentSteer,
}

/// Result returned once a steering action is in the worker's mailbox. The
/// worker acts on it at its next boundary and reports through events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSteeredResult {
    pub agent_id: String,
    pub task_id: String,
}
