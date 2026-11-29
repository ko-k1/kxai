use serde::{Deserialize, Serialize};

use crate::capability::Capability;
use crate::error::SystemError;
use crate::event::{ChatStaleRead, Event, InvalidatedAssumption, RenamedAssumption, StaleRead};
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
    /// A human steering a running worker.
    Steer(AgentSteer),
    /// Files the worker read changed under it; read them again.
    StaleReads(StaleRead),
    /// Files the worker read changed under it in a chat turn's commit.
    ChatStaleReads(ChatStaleRead),
    /// Assumptions the worker stated went out of date (I-077 S3); read
    /// what they name again, then restate or withdraw each.
    AssumptionsInvalidated(Vec<InvalidatedAssumption>),
    /// Assumptions the worker stated now name a renamed or moved
    /// definition (I-080 S3); they stay open.
    AssumptionsRenamed(Vec<RenamedAssumption>),
    Shutdown,
}

/// What a human asks of a running worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AgentSteer {
    /// Add a message before the worker's next model turn.
    Ask { text: String },
    /// Stop at the next model turn or tool call and wait.
    Interrupt,
    /// Wait for a human after every model turn and before every tool call.
    TakeControl,
    /// Go back to working alone.
    Release,
    /// Run the tool call that waits for a decision.
    Approve { call_id: String },
    /// Skip the tool call that waits for a decision.
    Deny {
        call_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the wire shape of a steering action, which the `agent.steer`
    /// RPC and HTTP route accept as JSON.
    #[test]
    fn steering_actions_are_tagged_by_action() {
        assert_eq!(
            serde_json::to_value(AgentSteer::Ask { text: "hi".into() }).unwrap(),
            serde_json::json!({"action": "ask", "text": "hi"})
        );
        assert_eq!(
            serde_json::to_value(AgentSteer::TakeControl).unwrap(),
            serde_json::json!({"action": "take_control"})
        );
        let deny: AgentSteer =
            serde_json::from_value(serde_json::json!({"action": "deny", "call_id": "c1"})).unwrap();
        assert_eq!(
            deny,
            AgentSteer::Deny {
                call_id: "c1".into(),
                reason: None
            }
        );
        assert!(
            serde_json::from_value::<AgentSteer>(serde_json::json!({"action": "pause"})).is_err()
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResultPayload {
    pub task_id: crate::id::TaskId,
    pub changes: Vec<crate::event::FileChange>,
    pub reasoning: String,
    pub token_usage: u64,
}
