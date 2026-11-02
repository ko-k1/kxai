//! The durable agent lifecycle (ADR-0014).
//!
//! Every agent execution moves through these states, and only through the
//! transitions [`check_transition`] allows. The runtime owns the state; this
//! module only decides which moves are legal.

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

/// Why a transition is being made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionCause {
    /// The ordinary course of execution.
    Execution,
    /// An explicit recovery or retry of a failed execution.
    Recovery,
}

/// A transition [`check_transition`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("lifecycle transition {from:?} -> {to:?} is not allowed for cause {cause:?}")]
pub struct LifecycleError {
    pub from: LifecycleState,
    pub to: LifecycleState,
    pub cause: TransitionCause,
}

/// Accept `from -> to` for `cause`, or say why not.
pub fn check_transition(
    from: LifecycleState,
    to: LifecycleState,
    cause: TransitionCause,
) -> Result<(), LifecycleError> {
    use LifecycleState::*;
    let allowed = match cause {
        TransitionCause::Execution => matches!(
            (from, to),
            (Created, Ready)
                | (Ready, Running)
                | (Running, Completed)
                | (Running, Failed)
                | (Running, Waiting)
                | (Waiting, Suspended)
                | (Suspended, Resuming)
                | (Resuming, Ready)
                // WHY: a snapshot can fail to reconstruct (stale revision,
                // unreadable state); without this edge the agent would be
                // stuck in Resuming forever.
                | (Resuming, Failed)
                | (Running, Cancelled)
                | (Waiting, Cancelled)
                | (Suspended, Cancelled)
                // WHY: the runtime already cancels queued tasks before they
                // run; their agents must be able to follow.
                | (Ready, Cancelled)
                | (Completed, Archived)
        ),
        // INVARIANT: recovery is the only way out of Failed, and it may not
        // be used to dress up any other move.
        TransitionCause::Recovery => matches!((from, to), (Failed, Ready)),
    };
    if allowed {
        Ok(())
    } else {
        Err(LifecycleError { from, to, cause })
    }
}

/// One agent's lifecycle state, changed only through legal transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lifecycle {
    state: LifecycleState,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl Lifecycle {
    /// A lifecycle starting in [`LifecycleState::Created`].
    pub fn new() -> Self {
        Self {
            state: LifecycleState::Created,
        }
    }

    /// A lifecycle restored at `state`, as read back from a snapshot.
    pub fn restored(state: LifecycleState) -> Self {
        Self { state }
    }

    /// The current state.
    pub fn state(&self) -> LifecycleState {
        self.state
    }

    /// Move to `to`; on refusal the state is unchanged.
    pub fn transition(
        &mut self,
        to: LifecycleState,
        cause: TransitionCause,
    ) -> Result<(), LifecycleError> {
        check_transition(self.state, to, cause)?;
        self.state = to;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::LifecycleState::*;
    use super::*;

    const EXECUTION_EDGES: [(LifecycleState, LifecycleState); 14] = [
        (Created, Ready),
        (Ready, Running),
        (Running, Completed),
        (Running, Failed),
        (Running, Waiting),
        (Waiting, Suspended),
        (Suspended, Resuming),
        (Resuming, Ready),
        (Resuming, Failed),
        (Running, Cancelled),
        (Waiting, Cancelled),
        (Suspended, Cancelled),
        (Ready, Cancelled),
        (Completed, Archived),
    ];

    #[test]
    fn exactly_the_listed_execution_transitions_are_allowed() {
        for from in LifecycleState::ALL {
            for to in LifecycleState::ALL {
                let expected = EXECUTION_EDGES.contains(&(from, to));
                let actual = check_transition(from, to, TransitionCause::Execution).is_ok();
                assert_eq!(actual, expected, "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn recovery_allows_only_failed_to_ready() {
        for from in LifecycleState::ALL {
            for to in LifecycleState::ALL {
                let expected = (from, to) == (Failed, Ready);
                let actual = check_transition(from, to, TransitionCause::Recovery).is_ok();
                assert_eq!(actual, expected, "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn failed_cannot_become_ready_in_the_ordinary_course() {
        let error = check_transition(Failed, Ready, TransitionCause::Execution).unwrap_err();
        assert_eq!(
            error,
            LifecycleError {
                from: Failed,
                to: Ready,
                cause: TransitionCause::Execution
            }
        );
    }

    #[test]
    fn terminal_states_lead_nowhere_but_archive() {
        for from in LifecycleState::ALL.into_iter().filter(|s| s.is_terminal()) {
            for to in LifecycleState::ALL.into_iter().filter(|to| *to != Archived) {
                for cause in [TransitionCause::Execution, TransitionCause::Recovery] {
                    assert!(
                        check_transition(from, to, cause).is_err(),
                        "{from:?} -> {to:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn waiting_and_suspended_hold_no_worker() {
        let holding: Vec<_> = LifecycleState::ALL
            .into_iter()
            .filter(|state| state.holds_worker())
            .collect();
        assert_eq!(holding, vec![Running, Resuming]);
    }

    #[test]
    fn a_refused_transition_leaves_the_state_unchanged() {
        let mut lifecycle = Lifecycle::new();
        assert!(
            lifecycle
                .transition(Running, TransitionCause::Execution)
                .is_err()
        );
        assert_eq!(lifecycle.state(), Created);

        lifecycle
            .transition(Ready, TransitionCause::Execution)
            .unwrap();
        lifecycle
            .transition(Running, TransitionCause::Execution)
            .unwrap();
        lifecycle
            .transition(Failed, TransitionCause::Execution)
            .unwrap();
        lifecycle
            .transition(Ready, TransitionCause::Recovery)
            .unwrap();
        assert_eq!(lifecycle.state(), Ready);
    }

    #[test]
    fn states_serialize_in_snake_case() {
        assert_eq!(serde_json::to_string(&Suspended).unwrap(), "\"suspended\"");
        assert_eq!(
            serde_json::from_str::<LifecycleState>("\"resuming\"").unwrap(),
            Resuming
        );
    }
}
