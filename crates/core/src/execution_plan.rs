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
    /// By group, then by layer; a step runs once the steps in its `after`
    /// merged, and steps that wait for nothing run in parallel.
    pub steps: Vec<PlanStep>,
}

/// One agent's share of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    /// The writable targets this step changes, named as the task names them.
    pub writes: Vec<String>,
    /// The steps (indices into the plan's steps) this one waits for: they
    /// change what its targets call (I-051 S4b). Empty for most steps.
    pub after: Vec<usize>,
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
    let plan = compile_decided(task, coupling, answer, decision);
    by_area(plan)
}

/// The plan of `task` as a step of a Domain Lead's area: it coordinates its
/// own steps when the analysis covered its targets and found two or more,
/// else it runs Single as any step (I-052 S4).
pub fn compile_area_step(task: &Task, coupling: &Coupling) -> ExecutionPlan {
    let decision = task_policy::decide_area_step(task, coupling);
    compile_decided(task, coupling, None, decision)
}

/// The fewest implementer steps across two or more areas that make a plan
/// run each area under a Domain Lead (I-052 S4).
pub const DOMAIN_LEAD_MIN_STEPS: usize = 4;

/// The area a target belongs to: a Rust target's crate directory, else its
/// first path component (`""` for a file at the root).
pub fn area_of(target: &str) -> String {
    let target = target.replace('\\', "/");
    if target.ends_with(".rs")
        && let Some(src) = crate::reference_coupling::rust_crate_src(&target)
    {
        return match src.as_str() {
            "src" => String::new(),
            other => other.strip_suffix("/src").unwrap_or(other).to_owned(),
        };
    }
    match target.split_once('/') {
        Some((first, _)) => first.to_owned(),
        None => String::new(),
    }
}

/// `plan` with its implementer steps grouped one per area, each run by a
/// Domain Lead, when it has at least [`DOMAIN_LEAD_MIN_STEPS`] of them across
/// two or more areas and their waits never loop between areas; else `plan`
/// unchanged. A Tester step stays last, on its own (I-052 S4).
pub fn by_area(mut plan: ExecutionPlan) -> ExecutionPlan {
    if plan.runs_as() != ExecutionShape::Coordinator {
        return plan;
    }
    let is_tester = |step: &PlanStep| {
        step.writes
            .iter()
            .all(|target| task_policy::is_tester_target(target))
    };
    let implementers: Vec<usize> = (0..plan.steps.len())
        .filter(|&index| !is_tester(&plan.steps[index]))
        .collect();
    if implementers.len() < DOMAIN_LEAD_MIN_STEPS {
        return plan;
    }
    // A step's area: its first target's; a step spanning areas keeps the plan flat.
    let mut step_area: Vec<Option<String>> = vec![None; plan.steps.len()];
    for &index in &implementers {
        let areas: std::collections::BTreeSet<String> = plan.steps[index]
            .writes
            .iter()
            .map(|target| area_of(target))
            .collect();
        if areas.len() != 1 {
            return plan;
        }
        step_area[index] = areas.into_iter().next();
    }
    let mut areas: Vec<String> = implementers
        .iter()
        .filter_map(|&index| step_area[index].clone())
        .collect();
    areas.sort();
    areas.dedup();
    if areas.len() < 2 {
        return plan;
    }
    let area_index = |area: &str| areas.iter().position(|known| known == area);
    let mut waits: Vec<std::collections::BTreeSet<usize>> = vec![Default::default(); areas.len()];
    let mut writes: Vec<Vec<String>> = vec![Vec::new(); areas.len()];
    for &index in &implementers {
        let Some(own) = step_area[index].as_deref().and_then(area_index) else {
            return plan;
        };
        writes[own].extend(plan.steps[index].writes.iter().cloned());
        for &earlier in &plan.steps[index].after {
            if let Some(other) = step_area[earlier].as_deref().and_then(area_index)
                && other != own
            {
                waits[own].insert(other);
            }
        }
    }
    // Kahn's order over the areas; a loop keeps the plan flat.
    let mut order = Vec::with_capacity(areas.len());
    let mut placed = vec![false; areas.len()];
    while order.len() < areas.len() {
        let Some(ready) = (0..areas.len())
            .find(|&area| !placed[area] && waits[area].iter().all(|&wait| placed[wait]))
        else {
            return plan;
        };
        placed[ready] = true;
        order.push(ready);
    }
    let mut position = vec![0; areas.len()];
    for (new, &old) in order.iter().enumerate() {
        position[old] = new;
    }
    let mut steps: Vec<PlanStep> = order
        .iter()
        .map(|&old| {
            let mut targets = writes[old].clone();
            targets.sort();
            let mut after: Vec<usize> = waits[old].iter().map(|&wait| position[wait]).collect();
            after.sort_unstable();
            PlanStep {
                writes: targets,
                after,
            }
        })
        .collect();
    let areas_count = steps.len();
    for (index, step) in plan.steps.iter().enumerate() {
        if is_tester(step) {
            let _ = index;
            steps.push(PlanStep {
                writes: step.writes.clone(),
                after: (0..areas_count).collect(),
            });
        }
    }
    plan.steps = steps;
    plan.decision
        .reasons
        .push(task_policy::PolicyReason::DomainLeads(areas_count));
    plan
}

/// [`compile_with_answer`] for a decision already made.
fn compile_decided(
    task: &Task,
    coupling: &Coupling,
    answer: Option<&GatewayAnswer>,
    decision: ModeDecision,
) -> ExecutionPlan {
    let answered = task_policy::answered_coupling(coupling, answer);
    let used = answered.as_ref().unwrap_or(coupling);
    let all_groups = task_policy::target_groups(task, used);
    // WHY apart: a Tester's file joins no group; it runs last, after every
    // step that changes what it tests (I-052 S2).
    let tester_step = decision
        .reasons
        .contains(&task_policy::PolicyReason::TesterStep);
    let (groups, testers) = if tester_step {
        task_policy::without_testers(all_groups)
    } else {
        (all_groups, Vec::new())
    };
    let mut steps: Vec<PlanStep> = match decision.runs_as {
        ExecutionShape::Worker => vec![PlanStep {
            writes: groups.into_iter().flatten().collect(),
            after: Vec::new(),
        }],
        // WHY the same condition as the decision: the plan must have the
        // steps the decision counted.
        ExecutionShape::Coordinator if task_policy::orders_by(used, answered.is_some()) => {
            task_policy::ordered_plan(&groups, &used.edges)
                .into_iter()
                .map(|step| PlanStep {
                    writes: step.writes,
                    after: step.after,
                })
                .collect()
        }
        ExecutionShape::Coordinator => groups
            .into_iter()
            .map(|writes| PlanStep {
                writes,
                after: Vec::new(),
            })
            .collect(),
    };
    // WHY only an accepted answer's order, and only acyclic: the analysis
    // found no direction here, and a loop would hold every step forever.
    let mut decision = decision;
    if let Some(answer) = answer.filter(|_| answered.is_some())
        && let Some(ordered) = order_by_planner(&steps, &answer.before)
    {
        steps = ordered;
        decision
            .reasons
            .push(task_policy::PolicyReason::PlannerOrdered);
    }
    if !testers.is_empty() {
        let after = (0..steps.len()).collect();
        steps.push(PlanStep {
            writes: testers,
            after,
        });
    }
    ExecutionPlan { decision, steps }
}

/// `steps` reordered so each `before` pair's step comes first, with the
/// waits it adds; `None` when no pair orders two different steps, or the
/// pairs form a cycle (I-052 S3).
fn order_by_planner(steps: &[PlanStep], before: &[(String, String)]) -> Option<Vec<PlanStep>> {
    let normalized = |target: &str| target.replace('\\', "/");
    let step_of = |target: &str| {
        let target = normalized(target);
        steps
            .iter()
            .position(|step| step.writes.iter().any(|write| normalized(write) == target))
    };
    let mut waits: Vec<std::collections::BTreeSet<usize>> = steps
        .iter()
        .map(|step| step.after.iter().copied().collect())
        .collect();
    let mut added = false;
    for (first, second) in before {
        if let (Some(first), Some(second)) = (step_of(first), step_of(second))
            && first != second
            && waits[second].insert(first)
        {
            added = true;
        }
    }
    if !added {
        return None;
    }
    // Kahn's order, by original index among the ready steps.
    let mut order = Vec::with_capacity(steps.len());
    let mut placed = vec![false; steps.len()];
    while order.len() < steps.len() {
        let ready = (0..steps.len())
            .find(|&index| !placed[index] && waits[index].iter().all(|&wait| placed[wait]))?;
        placed[ready] = true;
        order.push(ready);
    }
    let position: Vec<usize> = {
        let mut position = vec![0; steps.len()];
        for (new, &old) in order.iter().enumerate() {
            position[old] = new;
        }
        position
    };
    Some(
        order
            .iter()
            .map(|&old| {
                let mut after: Vec<usize> = waits[old].iter().map(|&wait| position[wait]).collect();
                after.sort_unstable();
                PlanStep {
                    writes: steps[old].writes.clone(),
                    after,
                }
            })
            .collect(),
    )
}

/// The fewest tokens a step gets, so a one-file step can still answer.
pub const STEP_TOKEN_FLOOR: u64 = 16_000;

/// `total` tokens divided among steps by their `weights` (their target
/// counts), each at least [`STEP_TOKEN_FLOOR`] (or `total`, if smaller).
///
/// WHY divided: every step's worker enforces its budget alone, so copying
/// the parent's budget into each would let a split task spend a multiple
/// of what it was granted (ADR-0013, AO3). The shares sum to `total`;
/// when the floor cannot hold for every step, they are equal.
pub fn split_tokens(total: u64, weights: &[usize]) -> Vec<u64> {
    let count = weights.len() as u64;
    if count == 0 {
        return Vec::new();
    }
    let floor = STEP_TOKEN_FLOOR.min(total);
    if floor.saturating_mul(count) > total {
        let each = total / count;
        let mut shares = vec![each; weights.len()];
        shares[0] += total - each * count;
        return shares;
    }
    // WHY repeat: raising a step to the floor takes tokens from the others,
    // which can push another below it.
    let mut floored = vec![false; weights.len()];
    let mut shares = vec![floor; weights.len()];
    loop {
        let fixed = floored.iter().filter(|fixed| **fixed).count() as u64;
        let free = total - floor * fixed;
        let weight: u128 = weights
            .iter()
            .zip(&floored)
            .filter(|(_, fixed)| !**fixed)
            .map(|(weight, _)| *weight as u128)
            .sum::<u128>()
            .max(1);
        let mut raised = false;
        for (index, weight_of) in weights.iter().enumerate() {
            if floored[index] {
                continue;
            }
            let share = (free as u128 * *weight_of as u128 / weight) as u64;
            if share < floor {
                floored[index] = true;
                raised = true;
            } else {
                shares[index] = share;
            }
        }
        if !raised {
            break;
        }
        shares.fill(floor);
    }
    let spent: u64 = shares.iter().sum();
    shares[0] += total - spent;
    shares
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_policy::tests::{answer, coupled, task};

    #[test]
    fn a_split_shares_its_budget_by_targets() {
        assert_eq!(split_tokens(200_000, &[2, 1, 1]), [100_000, 50_000, 50_000]);
        assert_eq!(split_tokens(200_000, &[1]), [200_000]);
        assert_eq!(split_tokens(100_000, &[1, 1, 1]), [33_334, 33_333, 33_333]);
        assert!(split_tokens(200_000, &[]).is_empty());
    }

    #[test]
    fn no_step_falls_below_the_floor_and_the_total_holds() {
        let shares = split_tokens(200_000, &[18, 1, 1]);
        assert_eq!(shares[1..], [STEP_TOKEN_FLOOR, STEP_TOKEN_FLOOR]);
        assert_eq!(shares.iter().sum::<u64>(), 200_000);

        let many = split_tokens(200_000, &[1; 20]);
        assert_eq!(
            many.iter().sum::<u64>(),
            200_000,
            "too many steps for the floor"
        );
        assert!(many.iter().all(|share| *share >= 10_000));

        assert_eq!(
            split_tokens(10_000, &[1, 1]),
            [5_000, 5_000],
            "a small total"
        );
    }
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

        let cycle = compile(
            &task(&["src/c.rs", "src/b.rs", "src/a.rs"]),
            &coupled(&[
                ("src/a.rs", "src/b.rs"),
                ("src/b.rs", "src/c.rs"),
                ("src/c.rs", "src/a.rs"),
            ]),
        );
        assert_eq!(cycle.decision.mode, ExecutionMode::Single);
        assert_eq!(
            writes(&cycle),
            vec![vec!["src/a.rs", "src/b.rs", "src/c.rs"]]
        );
    }

    fn plan_of(steps: &[(&[&str], &[usize])]) -> ExecutionPlan {
        ExecutionPlan {
            decision: ModeDecision {
                mode: task_policy::ExecutionMode::SmallMultiAgent,
                runs_as: ExecutionShape::Coordinator,
                reasons: Vec::new(),
                unresolved: Vec::new(),
            },
            steps: steps
                .iter()
                .map(|(writes, after)| PlanStep {
                    writes: writes.iter().map(|target| (*target).to_owned()).collect(),
                    after: after.to_vec(),
                })
                .collect(),
        }
    }

    fn shape_of(plan: &ExecutionPlan) -> Vec<(Vec<String>, Vec<usize>)> {
        plan.steps
            .iter()
            .map(|step| (step.writes.clone(), step.after.clone()))
            .collect()
    }

    #[test]
    fn four_steps_across_two_crates_run_under_one_domain_lead_each() {
        let grouped = by_area(plan_of(&[
            (&["crates/b/src/use_a.rs"], &[2]),
            (&["crates/b/src/other.rs"], &[]),
            (&["crates/a/src/defs.rs"], &[]),
            (&["crates/a/src/more.rs"], &[]),
            (&["crates/a/tests/koteli_1.rs"], &[0, 1, 2, 3]),
        ]));
        assert_eq!(
            shape_of(&grouped),
            vec![
                (
                    vec![
                        "crates/a/src/defs.rs".to_owned(),
                        "crates/a/src/more.rs".to_owned()
                    ],
                    vec![]
                ),
                (
                    vec![
                        "crates/b/src/other.rs".to_owned(),
                        "crates/b/src/use_a.rs".to_owned()
                    ],
                    vec![0]
                ),
                (vec!["crates/a/tests/koteli_1.rs".to_owned()], vec![0, 1]),
            ]
        );
        assert!(
            grouped
                .decision
                .reasons
                .contains(&task_policy::PolicyReason::DomainLeads(2))
        );

        for flat in [
            // Three steps: below the line.
            plan_of(&[
                (&["crates/a/src/x.rs"], &[]),
                (&["crates/b/src/y.rs"], &[]),
                (&["crates/b/src/z.rs"], &[]),
            ]),
            // One area.
            plan_of(&[
                (&["src/a.rs"], &[]),
                (&["src/b.rs"], &[]),
                (&["src/c.rs"], &[]),
                (&["src/d.rs"], &[]),
            ]),
            // Areas that would wait on each other.
            plan_of(&[
                (&["crates/a/src/x.rs"], &[]),
                (&["crates/b/src/y.rs"], &[0]),
                (&["crates/a/src/z.rs"], &[1]),
                (&["crates/b/src/w.rs"], &[]),
            ]),
        ] {
            let before = shape_of(&flat);
            let after = by_area(flat);
            assert_eq!(shape_of(&after), before);
            assert!(after.decision.reasons.is_empty());
        }
    }

    #[test]
    fn an_area_step_coordinates_only_on_a_complete_coupling_with_several_steps() {
        let separable = compile_area_step(
            &task(&["crates/a/src/x.rs", "crates/a/src/y.rs"]),
            &coupled(&[]),
        );
        assert_eq!(separable.runs_as(), ExecutionShape::Coordinator);
        assert_eq!(
            separable.decision.reasons,
            vec![task_policy::PolicyReason::DomainLead]
        );
        assert_eq!(separable.steps.len(), 2);

        let unknown = compile_area_step(
            &task(&["crates/a/src/x.rs", "crates/a/src/y.rs"]),
            &Coupling::unknown(),
        );
        assert_eq!(unknown.runs_as(), ExecutionShape::Worker);
        assert_eq!(
            unknown.decision.reasons,
            vec![task_policy::PolicyReason::ParentPlanStep]
        );

        let cycle = compile_area_step(
            &task(&["crates/a/src/x.rs", "crates/a/src/y.rs"]),
            &coupled(&[
                ("crates/a/src/x.rs", "crates/a/src/y.rs"),
                ("crates/a/src/y.rs", "crates/a/src/x.rs"),
            ]),
        );
        assert_eq!(
            cycle.runs_as(),
            ExecutionShape::Worker,
            "one group stays one worker"
        );
    }

    #[test]
    fn the_planners_before_pairs_order_the_steps_unless_they_loop() {
        let shape = |plan: &ExecutionPlan| -> Vec<(Vec<String>, Vec<usize>)> {
            plan.steps
                .iter()
                .map(|step| (step.writes.clone(), step.after.clone()))
                .collect()
        };
        let pairs = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(first, second)| ((*first).to_owned(), (*second).to_owned()))
                .collect()
        };
        let compiled = |before: &[(&str, &str)]| {
            let mut planner = answer(&[], Uncertainty::Low);
            planner.before = pairs(before);
            compile_with_answer(
                &task(&["docs/a.md", "docs/b.md", "docs/c.md"]),
                &Coupling::unknown(),
                Some(&planner),
            )
        };

        let ordered = compiled(&[("docs/c.md", "docs/a.md")]);
        assert_eq!(
            shape(&ordered),
            vec![
                (vec!["docs/b.md".to_owned()], vec![]),
                (vec!["docs/c.md".to_owned()], vec![]),
                (vec!["docs/a.md".to_owned()], vec![1]),
            ]
        );
        assert!(
            ordered
                .decision
                .reasons
                .contains(&task_policy::PolicyReason::PlannerOrdered)
        );

        for ignored in [
            compiled(&[("docs/a.md", "docs/b.md"), ("docs/b.md", "docs/a.md")]),
            compiled(&[("docs/a.md", "docs/x.md")]),
            compiled(&[]),
        ] {
            assert!(ignored.steps.iter().all(|step| step.after.is_empty()));
            assert!(
                !ignored
                    .decision
                    .reasons
                    .contains(&task_policy::PolicyReason::PlannerOrdered)
            );
        }

        let mut doubted = answer(&[], Uncertainty::High);
        doubted.before = pairs(&[("docs/c.md", "docs/a.md")]);
        let unanswered = compile_with_answer(
            &task(&["docs/a.md", "docs/b.md", "docs/c.md"]),
            &Coupling::unknown(),
            Some(&doubted),
        );
        assert!(
            unanswered.steps.iter().all(|step| step.after.is_empty()),
            "an answer the policy did not accept orders nothing"
        );
    }

    #[test]
    fn a_tester_target_becomes_the_last_step_after_every_other() {
        let steps = |plan: &ExecutionPlan| -> Vec<(Vec<String>, Vec<usize>)> {
            plan.steps
                .iter()
                .map(|step| (step.writes.clone(), step.after.clone()))
                .collect()
        };
        let one = compile(
            &task(&["src/lib.rs", "tests/koteli_01a2b3c4.rs"]),
            &Coupling::unknown(),
        );
        assert_eq!(one.runs_as(), ExecutionShape::Coordinator);
        assert_eq!(
            steps(&one),
            vec![
                (vec!["src/lib.rs".to_owned()], vec![]),
                (vec!["tests/koteli_01a2b3c4.rs".to_owned()], vec![0]),
            ]
        );
        assert!(
            one.decision
                .reasons
                .contains(&crate::task_policy::PolicyReason::TesterStep)
        );

        let chain = compile(
            &task(&["src/a.rs", "src/b.rs", "crates/x/tests/koteli_9.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs")]),
        );
        assert_eq!(
            steps(&chain),
            vec![
                (vec!["src/b.rs".to_owned()], vec![]),
                (vec!["src/a.rs".to_owned()], vec![0]),
                (vec!["crates/x/tests/koteli_9.rs".to_owned()], vec![0, 1]),
            ]
        );

        // A test file the delegation did not name for a Tester is a target
        // like any other.
        let plain = compile(&task(&["src/lib.rs", "tests/parse.rs"]), &coupled(&[]));
        assert!(
            !plain
                .decision
                .reasons
                .contains(&crate::task_policy::PolicyReason::TesterStep)
        );
        assert_eq!(plain.steps.len(), 2);
        assert!(plain.steps.iter().all(|step| step.after.is_empty()));
    }

    #[test]
    fn a_chain_of_calls_compiles_to_steps_that_wait_for_what_they_call() {
        let chain = compile(
            &task(&["src/c.rs", "src/b.rs", "src/a.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs"), ("src/b.rs", "src/c.rs")]),
        );

        assert_eq!(chain.runs_as(), ExecutionShape::Coordinator);
        assert_eq!(
            writes(&chain),
            vec![vec!["src/c.rs"], vec!["src/b.rs"], vec!["src/a.rs"]]
        );
        let after: Vec<Vec<usize>> = chain.steps.iter().map(|step| step.after.clone()).collect();
        assert_eq!(after, vec![vec![], vec![0], vec![0, 1]]);
    }

    #[test]
    fn coupled_targets_share_a_step_and_independent_ones_get_their_own() {
        let plan = compile(
            &task(&["src/lib.rs", "src/util.rs", "src/parser.rs"]),
            &coupled(&[
                ("src/lib.rs", "src/parser.rs"),
                ("src/parser.rs", "src/lib.rs"),
            ]),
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
