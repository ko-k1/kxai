use serde::{Deserialize, Serialize};

use crate::capability::Capability;
use crate::error::SystemError;
use crate::event::Event;
use crate::id::{AgentId, ResourceId};
use crate::task::Task;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
    TaskRequest(Task),
    TaskResult(Result<TaskResultPayload, SystemError>),
    CapabilityRequest {
        agent: AgentId,
        required: Capability,
    },
    CapabilityResponse {
        granted: bool,
    },
    LockRequest {
        resource: ResourceId,
        agent: AgentId,
    },
    LockResponse {
        acquired: bool,
    },
    Event(Event),
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResultPayload {
    pub task_id: crate::id::TaskId,
    pub changes: Vec<crate::event::FileChange>,
    pub reasoning: String,
    pub token_usage: u64,
}
