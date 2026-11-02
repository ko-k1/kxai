//! The durable agent lifecycle states (ADR-0014).
//!
//! The states live here so events can carry them; which moves between them
//! are legal is decided in `koteli_core::execution`.

use serde::{Deserialize, Serialize};

/// Where one agent execution stands in its lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleState {
    /// Initialized; not yet admitted to run.
    Created,
    /// Admitted and waiting for an execution worker.
    Ready,
    /// Executing a slice on a worker.
    Running,
    /// Waiting for external input or an operation, still in memory.
    Waiting,
    /// Persisted with its execution resources released.
    Suspended,
    /// Reconstructing its state from a snapshot.
    Resuming,
    /// Finished its execution. Not proof the task is verified.
    Completed,
    /// Hit a failure it cannot recover from by itself.
    Failed,
    /// Explicitly cancelled.
    Cancelled,
    /// Kept for history only.
    Archived,
}

impl LifecycleState {
    /// Every state, in declaration order.
    pub const ALL: [LifecycleState; 10] = [
        LifecycleState::Created,
        LifecycleState::Ready,
        LifecycleState::Running,
        LifecycleState::Waiting,
        LifecycleState::Suspended,
        LifecycleState::Resuming,
        LifecycleState::Completed,
        LifecycleState::Failed,
        LifecycleState::Cancelled,
        LifecycleState::Archived,
    ];

    /// The state's wire name, as events carry it.
    pub fn as_str(self) -> &'static str {
        match self {
            LifecycleState::Created => "created",
            LifecycleState::Ready => "ready",
            LifecycleState::Running => "running",
            LifecycleState::Waiting => "waiting",
            LifecycleState::Suspended => "suspended",
            LifecycleState::Resuming => "resuming",
            LifecycleState::Completed => "completed",
            LifecycleState::Failed => "failed",
            LifecycleState::Cancelled => "cancelled",
            LifecycleState::Archived => "archived",
        }
    }

    /// No transition leaves this state except into [`LifecycleState::Archived`].
    ///
    /// `Failed` is not terminal: an explicit recovery may make it ready again.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            LifecycleState::Completed | LifecycleState::Cancelled | LifecycleState::Archived
        )
    }

    /// The state occupies an execution worker.
    ///
    /// INVARIANT: `Waiting` and `Suspended` never do, so an agent blocked on
    /// an external event cannot starve the scheduler.
    pub fn holds_worker(self) -> bool {
        matches!(self, LifecycleState::Running | LifecycleState::Resuming)
    }
}

#[cfg(test)]
mod tests {
    use super::LifecycleState;

    #[test]
    fn each_state_reads_as_its_wire_name() {
        for state in LifecycleState::ALL {
            assert_eq!(
                serde_json::to_value(state).unwrap(),
                serde_json::Value::from(state.as_str())
            );
        }
    }
}
