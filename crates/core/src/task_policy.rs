//! Deterministic choice of how a task is executed.
//!
//! The policy step of adaptive orchestration's decision sequence (ADR-0013,
//! slice AO2): rules over the task's brief and its structure pick an
//! execution mode and the shape that runs it today. The same task and
//! structure always get the same decision. What the rules cannot settle is
//! recorded as unresolved, for an LLM gateway to answer later, never guessed.

use std::collections::BTreeMap;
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
    /// A `CoordinatorAgent` with one child per group of coupled targets.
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

/// One target calling code that another target defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEdge {
    pub caller: String,
    pub callee: String,
}

/// How a task's writable targets depend on one another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coupling {
    /// Every call between two targets that the analysis found.
    pub edges: Vec<CallEdge>,
    /// Whether every target was analyzed, so that targets without an edge
    /// are known to be independent rather than merely not seen coupled.
    pub complete: bool,
}

impl Coupling {
    /// Nothing is known about the targets' structure.
    pub fn unknown() -> Self {
        Self::default()
    }
}

/// One rule that shaped a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyReason {
    /// The task writes at most one target.
    OneTarget,
    /// Every target is coupled to the others, so splitting them could change
    /// one side of a call without the other.
    AllTargetsCoupled,
    /// The task's risk assessment is high.
    HighRisk,
    /// Groups of targets that can change independently of one another.
    SeparableGroups(usize),
    /// The mode is not built yet; the decision runs on the nearest shape.
    ModeNotBuilt(ExecutionMode),
}

impl fmt::Display for PolicyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OneTarget => f.write_str("one writable target"),
            Self::AllTargetsCoupled => f.write_str("all targets are coupled"),
            Self::HighRisk => f.write_str("high risk"),
            Self::SeparableGroups(count) => write!(f, "{count} separable groups"),
            Self::ModeNotBuilt(mode) => write!(f, "{} is not built yet", mode.as_str()),
        }
    }
}

/// A question the rules could not settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unresolved {
    /// Whether the targets depend on one another is not fully known.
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
/// The first matching rule wins: a single target, then targets that all
/// form one coupled group, run on one worker; a high-risk task asks for Full
/// Orchestrated; any other multi-target task is Small Multi-Agent. File
/// counts only tell one target from several — they never pick between the
/// multi-agent modes.
pub fn decide(task: &Task, coupling: &Coupling) -> ModeDecision {
    let groups = target_groups(task, coupling);
    let targets: usize = groups.iter().map(Vec::len).sum();
    if targets < 2 {
        return single(PolicyReason::OneTarget);
    }
    if groups.len() == 1 {
        return single(PolicyReason::AllTargetsCoupled);
    }
    let unresolved = if coupling.complete {
        Vec::new()
    } else {
        vec![Unresolved::CouplingUnknown]
    };
    if task.brief.risk.level == RiskLevel::High {
        // WHY the coordinator: routing changes only where the mode differs;
        // until Full Orchestrated is built (AO7) the task keeps the shape it
        // ran on before.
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
        reasons: vec![PolicyReason::SeparableGroups(groups.len())],
        unresolved,
    }
}

/// The task's distinct writable targets, grouped so that targets joined by a
/// chain of call edges share a group.
///
/// Groups and their members are in path order, so the same task and
/// coupling always give the same groups. Targets are named as the task
/// names them; edges match them with `/` separators on every platform.
pub fn target_groups(task: &Task, coupling: &Coupling) -> Vec<Vec<String>> {
    let targets: BTreeMap<String, String> = task
        .writable_paths()
        .iter()
        .map(|path| {
            let target = path.to_string_lossy().into_owned();
            (separators(&target), target)
        })
        .collect();
    let keys: Vec<&String> = targets.keys().collect();
    let mut parent: Vec<usize> = (0..keys.len()).collect();
    let index = |name: &str| keys.iter().position(|key| *key == &separators(name));
    for edge in &coupling.edges {
        if let (Some(caller), Some(callee)) = (index(&edge.caller), index(&edge.callee)) {
            let (caller, callee) = (root(&parent, caller), root(&parent, callee));
            // INVARIANT: the smaller index is the root, so each group's root
            // is its first target in path order.
            parent[caller.max(callee)] = caller.min(callee);
        }
    }
    let mut groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (position, key) in keys.iter().enumerate() {
        groups
            .entry(root(&parent, position))
            .or_default()
            .push(targets[*key].clone());
    }
    groups.into_values().collect()
}

fn root(parent: &[usize], mut node: usize) -> usize {
    while parent[node] != node {
        node = parent[node];
    }
    node
}

fn separators(target: &str) -> String {
    target.replace('\\', "/")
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
pub(crate) mod tests {
    use super::*;
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, RiskAssessment, RiskFactor, Scope, TaskBudget, TaskState,
        ToolPermissions,
    };

    pub(crate) fn task(targets: &[&str]) -> Task {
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

    pub(crate) fn coupled(edges: &[(&str, &str)]) -> Coupling {
        Coupling {
            edges: edges
                .iter()
                .map(|(caller, callee)| CallEdge {
                    caller: (*caller).into(),
                    callee: (*callee).into(),
                })
                .collect(),
            complete: true,
        }
    }

    fn high_risk(mut task: Task) -> Task {
        task.brief.risk =
            RiskAssessment::from_factors(vec![RiskFactor::SecuritySensitive("src/auth.rs".into())]);
        task
    }

    #[test]
    fn one_target_runs_single_on_a_worker() {
        for targets in [&[][..], &["src/lib.rs"], &["src/lib.rs", "src/lib.rs"]] {
            let decision = decide(&task(targets), &Coupling::unknown());

            assert_eq!(decision.mode, ExecutionMode::Single, "{targets:?}");
            assert_eq!(decision.runs_as, ExecutionShape::Worker);
            assert_eq!(decision.reasons, vec![PolicyReason::OneTarget]);
            assert!(decision.unresolved.is_empty());
        }
    }

    #[test]
    fn targets_all_coupled_run_single_on_a_worker() {
        let decision = decide(
            &task(&["src/a.rs", "src/b.rs", "src/c.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs"), ("src/c.rs", "src/b.rs")]),
        );

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
        assert_eq!(decision.reasons, vec![PolicyReason::AllTargetsCoupled]);
    }

    #[test]
    fn full_coupling_outranks_high_risk() {
        let decision = decide(
            &high_risk(task(&["src/a.rs", "src/b.rs"])),
            &coupled(&[("src/a.rs", "src/b.rs")]),
        );

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
    }

    #[test]
    fn high_risk_asks_for_full_orchestrated_and_runs_on_the_coordinator() {
        let decision = decide(
            &high_risk(task(&["src/auth.rs", "src/b.rs"])),
            &coupled(&[]),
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
    fn separable_groups_run_small_multi_agent_on_the_coordinator() {
        let decision = decide(
            &task(&["src/a.rs", "src/b.rs", "src/c.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs")]),
        );

        assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(decision.reasons, vec![PolicyReason::SeparableGroups(2)]);
        assert!(decision.unresolved.is_empty());
    }

    #[test]
    fn incomplete_coupling_is_recorded_as_unresolved() {
        let decision = decide(&task(&["docs/a.md", "docs/b.md"]), &Coupling::unknown());

        assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(decision.unresolved, vec![Unresolved::CouplingUnknown]);
    }

    #[test]
    fn groups_join_chains_and_keep_path_order() {
        let groups = target_groups(
            &task(&["src/e.rs", "src/c.rs", "src/a.rs", "src/d.rs", "src/b.rs"]),
            &coupled(&[("src/a.rs", "src/c.rs"), ("src/e.rs", "src/c.rs")]),
        );

        assert_eq!(
            groups,
            vec![
                vec!["src/a.rs", "src/c.rs", "src/e.rs"],
                vec!["src/b.rs"],
                vec!["src/d.rs"],
            ]
        );
    }

    #[test]
    fn groups_name_targets_as_the_task_does_and_ignore_foreign_edges() {
        let groups = target_groups(
            &task(&[r"src\a.rs", "src/b.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs"), ("src/x.rs", "src/a.rs")]),
        );

        assert_eq!(groups, vec![vec![r"src\a.rs", "src/b.rs"]]);
    }
}
