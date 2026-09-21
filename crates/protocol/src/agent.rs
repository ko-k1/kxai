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
