//! The execution plan a task's mode decision compiles to.
//!
//! The last step of adaptive orchestration's decision sequence (ADR-0013,
//! slice AO3): the system, not an agent, decides which targets each agent
//! changes. A step is a group of targets that must change together, so a
//! coordinator runs the fewest children that keep every call between targets
//! inside one worker.

use koteli_shared::task::Task;

use crate::task_policy::{self, Coupling, ExecutionShape, GatewayAnswer, ModeDecision};

/// What runs a task: the mode decision and the steps that carry it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionPlan {
    pub decision: ModeDecision,
    /// In path order of each step's first target; steps run in parallel.
    pub steps: Vec<PlanStep>,
}

/// One agent's share of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    /// The writable targets this step changes, named as the task names them.
    pub writes: Vec<String>,
}

impl ExecutionPlan {
    /// The shape that runs the plan: a coordinator for several steps.
    pub fn runs_as(&self) -> ExecutionShape {
        self.decision.runs_as
    }
}

/// Compile the plan for `task`, given how its targets are coupled.
///
/// A plan the decision runs on a worker has one step with every target;
/// otherwise each group of coupled targets is its own step.
pub fn compile(task: &Task, coupling: &Coupling) -> ExecutionPlan {
    compile_with_answer(task, coupling, None)
}

/// [`compile`], with the LLM gateway's answer to an incomplete coupling.
pub fn compile_with_answer(
    task: &Task,
    coupling: &Coupling,
    answer: Option<&GatewayAnswer>,
) -> ExecutionPlan {
    let decision = task_policy::decide_with_answer(task, coupling, answer);
    let answered = task_policy::answered_coupling(coupling, answer);
    let groups = task_policy::target_groups(task, answered.as_ref().unwrap_or(coupling));
    let steps = match decision.runs_as {
        ExecutionShape::Worker => vec![PlanStep {
            writes: groups.into_iter().flatten().collect(),
        }],
        ExecutionShape::Coordinator => groups
            .into_iter()
            .map(|writes| PlanStep { writes })
            .collect(),
    };
    ExecutionPlan { decision, steps }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_policy::tests::{answer, coupled, task};
    use crate::task_policy::{ExecutionMode, Uncertainty};

    fn writes(plan: &ExecutionPlan) -> Vec<Vec<&str>> {
        plan.steps
            .iter()
            .map(|step| step.writes.iter().map(String::as_str).collect())
            .collect()
    }

    #[test]
    fn a_single_plan_has_one_step_with_every_target() {
        let one = compile(&task(&["src/lib.rs"]), &Coupling::unknown());
        assert_eq!(writes(&one), vec![vec!["src/lib.rs"]]);
        assert_eq!(one.runs_as(), ExecutionShape::Worker);

        let chain = compile(
            &task(&["src/c.rs", "src/b.rs", "src/a.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs"), ("src/b.rs", "src/c.rs")]),
        );
        assert_eq!(chain.decision.mode, ExecutionMode::Single);
        assert_eq!(
            writes(&chain),
            vec![vec!["src/a.rs", "src/b.rs", "src/c.rs"]]
        );
    }

    #[test]
    fn coupled_targets_share_a_step_and_independent_ones_get_their_own() {
        let plan = compile(
            &task(&["src/lib.rs", "src/util.rs", "src/parser.rs"]),
            &coupled(&[("src/lib.rs", "src/parser.rs")]),
        );

        assert_eq!(plan.decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(plan.runs_as(), ExecutionShape::Coordinator);
        assert_eq!(
            writes(&plan),
            vec![vec!["src/lib.rs", "src/parser.rs"], vec!["src/util.rs"]]
        );
    }

    #[test]
    fn unknown_coupling_keeps_each_target_in_its_own_step() {
        let plan = compile(&task(&["docs/b.md", "docs/a.md"]), &Coupling::unknown());

        assert_eq!(writes(&plan), vec![vec!["docs/a.md"], vec!["docs/b.md"]]);
        assert!(!plan.decision.unresolved.is_empty());
    }

    #[test]
    fn a_gateway_answer_groups_the_steps_of_an_unknown_coupling() {
        let plan = compile_with_answer(
            &task(&["docs/c.md", "docs/b.md", "docs/a.md"]),
            &Coupling::unknown(),
            Some(&answer(&[&["docs/c.md", "docs/a.md"]], Uncertainty::Low)),
        );

        assert_eq!(
            writes(&plan),
            vec![vec!["docs/a.md", "docs/c.md"], vec!["docs/b.md"]]
        );
        assert!(plan.decision.unresolved.is_empty());
    }
}
