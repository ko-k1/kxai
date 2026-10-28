//! Deterministic choice of how a task is executed.
//!
//! The policy step of adaptive orchestration's decision sequence (ADR-0013,
//! slice AO2): rules over the task's brief and its structure pick an
//! execution mode and the shape that runs it today. The same task and
//! structure always get the same decision. What the rules cannot settle is
//! recorded as unresolved, for an LLM gateway to answer later, never guessed.

use std::collections::BTreeSet;
use std::fmt;

use koteli_shared::task::{RiskLevel, Task};

/// How a task's work is structured, independent of what runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// One agent reasons, executes, and verifies alone.
    Single,
    /// A few workers share the work.
    SmallMultiAgent,
    /// Specialists with separate contexts, managed by the root.
    FullOrchestrated,
}

impl ExecutionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::SmallMultiAgent => "small-multi-agent",
            Self::FullOrchestrated => "full-orchestrated",
        }
    }
}

/// The agent behavior that runs a decision today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionShape {
    /// One `CodeWorkerAgent`.
    Worker,
    /// A `CoordinatorAgent` with one child per writable target.
    Coordinator,
}

impl ExecutionShape {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Coordinator => "coordinator",
        }
    }
}

/// Whether a task's writable targets depend on one another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coupling {
    /// No target calls code another target defines.
    Independent,
    /// `caller` calls code that `callee` defines.
    Coupled { caller: String, callee: String },
    /// The structure could not be analyzed, such as for non-Rust targets.
    Unknown,
}

/// One rule that shaped a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyReason {
    /// The task writes at most one target.
    OneTarget,
    /// Two targets are coupled, so a per-target split could change one side
    /// of a call without the other.
    CoupledTargets { caller: String, callee: String },
    /// The task's risk assessment is high.
    HighRisk,
    /// Several targets that can change independently.
    SeparableTargets(usize),
    /// The mode is not built yet; the decision runs on the nearest shape.
    ModeNotBuilt(ExecutionMode),
}

impl fmt::Display for PolicyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OneTarget => f.write_str("one writable target"),
            Self::CoupledTargets { caller, callee } => {
                write!(f, "coupled targets: {caller} calls into {callee}")
            }
            Self::HighRisk => f.write_str("high risk"),
            Self::SeparableTargets(count) => write!(f, "{count} separable targets"),
            Self::ModeNotBuilt(mode) => write!(f, "{} is not built yet", mode.as_str()),
        }
    }
}

/// A question the rules could not settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unresolved {
    /// Whether the targets depend on one another is not known.
    CouplingUnknown,
}

impl Unresolved {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CouplingUnknown => "coupling of the targets is unknown",
        }
    }
}

/// The policy's answer for one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeDecision {
    pub mode: ExecutionMode,
    pub runs_as: ExecutionShape,
    pub reasons: Vec<PolicyReason>,
    pub unresolved: Vec<Unresolved>,
}

/// Decide how `task` is executed, given how its targets are coupled.
///
/// The first matching rule wins: a single target, then coupled targets, run
/// on one worker; a high-risk task asks for Full Orchestrated; any other
/// multi-target task is Small Multi-Agent. File counts only tell one target
/// from several — they never pick between the multi-agent modes.
pub fn decide(task: &Task, coupling: &Coupling) -> ModeDecision {
    let targets: BTreeSet<_> = task.writable_paths().into_iter().collect();
    if targets.len() < 2 {
        return single(PolicyReason::OneTarget);
    }
    if let Coupling::Coupled { caller, callee } = coupling {
        return single(PolicyReason::CoupledTargets {
            caller: caller.clone(),
            callee: callee.clone(),
        });
    }
    let unresolved = if *coupling == Coupling::Unknown {
        vec![Unresolved::CouplingUnknown]
    } else {
        Vec::new()
    };
    if task.brief.risk.level == RiskLevel::High {
        // WHY the coordinator: AO2 changes routing only where the mode
        // differs; until Full Orchestrated is built (AO3, AO7) the task keeps
        // the shape it ran on before.
        return ModeDecision {
            mode: ExecutionMode::FullOrchestrated,
            runs_as: ExecutionShape::Coordinator,
            reasons: vec![
                PolicyReason::HighRisk,
                PolicyReason::ModeNotBuilt(ExecutionMode::FullOrchestrated),
            ],
            unresolved,
        };
    }
    ModeDecision {
        mode: ExecutionMode::SmallMultiAgent,
        runs_as: ExecutionShape::Coordinator,
        reasons: vec![PolicyReason::SeparableTargets(targets.len())],
        unresolved,
    }
}

fn single(reason: PolicyReason) -> ModeDecision {
    ModeDecision {
        mode: ExecutionMode::Single,
        runs_as: ExecutionShape::Worker,
        reasons: vec![reason],
        unresolved: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, RiskAssessment, RiskFactor, Scope, TaskBudget, TaskState,
        ToolPermissions,
    };

    fn task(targets: &[&str]) -> Task {
        Task {
            id: TaskId::new(),
            description: "change".into(),
            kind: "implement".into(),
            state: TaskState::Pending,
            priority: 100,
            dependencies: Vec::new(),
            owner: None,
            context_refs: targets
                .iter()
                .map(|id| ContextRef {
                    kind: ContextKind::File,
                    id: (*id).into(),
                    scope: Scope::ReadWrite,
                })
                .collect(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            session: None,
            parent: None,
            brief: Default::default(),
        }
    }

    fn high_risk(mut task: Task) -> Task {
        task.brief.risk =
            RiskAssessment::from_factors(vec![RiskFactor::SecuritySensitive("src/auth.rs".into())]);
        task
    }

    fn coupled() -> Coupling {
        Coupling::Coupled {
            caller: "src/a.rs".into(),
            callee: "src/b.rs".into(),
        }
    }

    #[test]
    fn one_target_runs_single_on_a_worker() {
        for targets in [&[][..], &["src/lib.rs"], &["src/lib.rs", "src/lib.rs"]] {
            let decision = decide(&task(targets), &Coupling::Unknown);

            assert_eq!(decision.mode, ExecutionMode::Single, "{targets:?}");
            assert_eq!(decision.runs_as, ExecutionShape::Worker);
            assert_eq!(decision.reasons, vec![PolicyReason::OneTarget]);
            assert!(decision.unresolved.is_empty());
        }
    }

    #[test]
    fn coupled_targets_run_single_on_a_worker() {
        let decision = decide(&task(&["src/a.rs", "src/b.rs"]), &coupled());

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
        assert_eq!(
            decision.reasons,
            vec![PolicyReason::CoupledTargets {
                caller: "src/a.rs".into(),
                callee: "src/b.rs".into(),
            }]
        );
    }

    #[test]
    fn coupling_outranks_high_risk() {
        let decision = decide(&high_risk(task(&["src/a.rs", "src/b.rs"])), &coupled());

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
    }

    #[test]
    fn high_risk_asks_for_full_orchestrated_and_runs_on_the_coordinator() {
        let decision = decide(
            &high_risk(task(&["src/auth.rs", "src/b.rs"])),
            &Coupling::Independent,
        );

        assert_eq!(decision.mode, ExecutionMode::FullOrchestrated);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(
            decision.reasons,
            vec![
                PolicyReason::HighRisk,
                PolicyReason::ModeNotBuilt(ExecutionMode::FullOrchestrated),
            ]
        );
        assert!(decision.unresolved.is_empty());
    }

    #[test]
    fn independent_targets_run_small_multi_agent_on_the_coordinator() {
        let decision = decide(&task(&["src/a.rs", "src/b.rs"]), &Coupling::Independent);

        assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(decision.reasons, vec![PolicyReason::SeparableTargets(2)]);
        assert!(decision.unresolved.is_empty());
    }

    #[test]
    fn unknown_coupling_is_recorded_as_unresolved() {
        let decision = decide(&task(&["docs/a.md", "docs/b.md"]), &Coupling::Unknown);

        assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(decision.unresolved, vec![Unresolved::CouplingUnknown]);
    }
}
