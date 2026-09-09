use serde::{Deserialize, Serialize};

use crate::capability::Capability;
use crate::error::SystemError;
use crate::event::Event;
use crate::id::{AgentId, ResourceId};
use crate::task::Task;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
    // Boxed: `Task` is large and `SendError<Message>` must stay small enough
    // to return by value (`clippy::result_large_err`).
    TaskRequest(Box<Task>),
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
    // Boxed: `Event` (via `LlmCallTelemetry`) is large; see `TaskRequest`.
    Event(Box<Event>),
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResultPayload {
    pub task_id: crate::id::TaskId,
    pub changes: Vec<crate::event::FileChange>,
    pub reasoning: String,
    pub token_usage: u64,
}
