//! Re-evaluating a split task's plan from what its sub-tasks' checks found
//! (ADR-0013, slice AO6).
//!
//! The policy groups targets by predicted coupling. When a sub-task's own
//! failed checks name a target of another step, the prediction was wrong:
//! those steps must change together. The trigger is the runtime's recorded
//! evidence alone, and the joined step holds only targets the plan already
//! had, so a re-plan never widens what the task may write.

use std::fmt;

use crate::completion_gate::GATE_CHECK;
use crate::execution_plan::PlanStep;
use crate::validation::{ValidationResult, ValidationStatus};

/// The other steps whose targets `checks`' failures name, in step order;
/// empty when the failure names none.
///
/// WHY failed checks only: a passed or skipped check's message is no
/// evidence that the change broke anything. A refused completion gate is a
/// human's decision, not a finding, so it never triggers a re-plan.
pub fn missed_coupling(
    checks: &[ValidationResult],
    steps: &[PlanStep],
    failed_step: usize,
) -> Vec<usize> {
    let messages: Vec<&str> = checks
        .iter()
        .filter(|check| check.status == ValidationStatus::Failed && check.check_name != GATE_CHECK)
        .filter_map(|check| check.message.as_deref())
        .collect();
    steps
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != failed_step)
        .filter(|(_, step)| {
            step.writes
                .iter()
                .any(|target| messages.iter().any(|message| names(message, target)))
        })
        .map(|(index, _)| index)
        .collect()
}

/// Whether `message` names `target`: a file as a whole path, a directory
/// (`src/x/`) as the start of one.
///
/// WHY bounded on both sides: `src/a.rs` must not match `lib/src/a.rs` or
/// `src/a.rsx`.
pub(crate) fn names(message: &str, target: &str) -> bool {
    let is_path_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/');
    message.match_indices(target).any(|(at, _)| {
        let before = message[..at].chars().next_back();
        let after = message[at + target.len()..].chars().next();
        let starts = before.is_none_or(|c| !is_path_char(c));
        let ends =
            target.ends_with('/') || after.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        starts && ends
    })
}

/// One re-plan: the failed step joined with the steps its failure named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReEvaluation {
    /// The failed step's targets.
    pub failed: Vec<String>,
    /// The named steps' targets.
    pub named: Vec<String>,
    /// The step that replaces them, targets sorted.
    pub joined: PlanStep,
}

impl ReEvaluation {
    /// Join `steps[failed]` with `steps[named]`.
    pub fn join(steps: &[PlanStep], failed: usize, named: &[usize]) -> Self {
        let failed_targets = steps[failed].writes.clone();
        let named_targets: Vec<String> = named
            .iter()
            .flat_map(|index| steps[*index].writes.iter().cloned())
            .collect();
        let mut writes: Vec<String> = failed_targets
            .iter()
            .chain(&named_targets)
            .cloned()
            .collect();
        writes.sort();
        writes.dedup();
        Self {
            failed: failed_targets,
            named: named_targets,
            joined: PlanStep { writes },
        }
    }
}

impl fmt::Display for ReEvaluation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}] failed naming {}; joined [{}]",
            self.failed.join(", "),
            self.named.join(", "),
            self.joined.writes.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(groups: &[&[&str]]) -> Vec<PlanStep> {
        groups
            .iter()
            .map(|group| PlanStep {
                writes: group.iter().map(|target| (*target).into()).collect(),
            })
            .collect()
    }

    fn failed(message: &str) -> ValidationResult {
        ValidationResult {
            check_name: "TypeCheck".into(),
            status: ValidationStatus::Failed,
            is_hard: true,
            message: Some(message.into()),
            run: None,
        }
    }

    #[test]
    fn a_failure_naming_a_sibling_target_reveals_missed_coupling() {
        let plan = steps(&[&["src/a.rs"], &["src/b.rs"], &["src/x/"], &["docs/c.md"]]);
        let cases: &[(&str, &[usize])] = &[
            (
                "error[E0425]: cannot find function `old` --> src/b.rs:3:5",
                &[1],
            ),
            ("error: --> src/x/y.rs:1:1 and src/b.rs:2:2", &[1, 2]),
            ("error in src/a.rs:4:1", &[]),
            ("error in lib/src/b.rs:1:1", &[]),
            ("error in src/b.rsx", &[]),
            ("no file named", &[]),
        ];
        for (message, expected) in cases {
            assert_eq!(
                missed_coupling(&[failed(message)], &plan, 0),
                *expected,
                "{message}"
            );
        }
    }

    #[test]
    fn only_failed_checks_count_as_evidence() {
        let plan = steps(&[&["src/a.rs"], &["src/b.rs"]]);
        let mut passed = failed("warning in src/b.rs:1:1");
        passed.status = ValidationStatus::Passed;
        let mut skipped = passed.clone();
        skipped.status = ValidationStatus::Skipped;
        assert!(missed_coupling(&[passed, skipped], &plan, 0).is_empty());
        assert!(missed_coupling(&[], &plan, 0).is_empty());
        let mut refused = failed("not approved for src/b.rs");
        refused.check_name = GATE_CHECK.into();
        assert!(
            missed_coupling(&[refused], &plan, 0).is_empty(),
            "a human's refusal is no evidence of coupling"
        );
    }

    #[test]
    fn a_join_holds_each_target_once_in_order() {
        let plan = steps(&[&["src/b.rs"], &["src/a.rs", "src/c.rs"], &["src/d.rs"]]);
        let re_evaluation = ReEvaluation::join(&plan, 0, &[1]);
        assert_eq!(
            re_evaluation.joined.writes,
            ["src/a.rs", "src/b.rs", "src/c.rs"]
        );
        assert_eq!(
            re_evaluation.to_string(),
            "[src/b.rs] failed naming src/a.rs, src/c.rs; joined [src/a.rs, src/b.rs, src/c.rs]"
        );
    }
}
