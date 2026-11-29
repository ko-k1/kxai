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
use crate::runtime::{AttemptOutcome, AttemptTiming, FailureKind};
use crate::validation::{ValidationResult, ValidationStatus};
use crate::workflow::{READS_CHECK, WRITES_CHECK};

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
        // WHY: the joined step keeps waiting for what its parts waited for,
        // except one another, which it now changes itself.
        let joined_steps: Vec<usize> = std::iter::once(failed)
            .chain(named.iter().copied())
            .collect();
        let mut after: Vec<usize> = joined_steps
            .iter()
            .flat_map(|index| steps[*index].after.iter().copied())
            .filter(|index| !joined_steps.contains(index))
            .collect();
        after.sort_unstable();
        after.dedup();
        Self {
            failed: failed_targets,
            named: named_targets,
            joined: PlanStep { writes, after },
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

/// The numbers (from 1) of `attempts`' last two when they failed the same
/// way: the earlier one was retried, both failed the same checks with the
/// same messages, and both ran on the same model. `None` otherwise.
///
/// WHY the same model: a profile's `escalate` chain moves a rejected
/// attempt's retry to a stronger model, which may well fix what the last
/// one could not, so only a repeat on one model shows retrying has stopped
/// helping (I-034 design, trigger P). WHY exact messages: a message that
/// changed is some sign of change, and a missed repeat only retries as
/// before.
pub fn no_progress(attempts: &[AttemptTiming]) -> Option<(usize, usize)> {
    type Failures<'a> = std::collections::BTreeSet<(&'a str, Option<&'a str>)>;
    fn failures(attempt: &AttemptTiming) -> Option<Failures<'_>> {
        let failed: Failures<'_> = attempt
            .checks
            .iter()
            .filter(|check| check.is_failed())
            .map(|check| (check.check_name.as_str(), check.message.as_deref()))
            .collect();
        // WHY: files moved on by someone else and a human's refusal say
        // nothing about whether the change is getting closer.
        (!failed.is_empty()
            && failed
                .iter()
                .all(|(name, _)| ![READS_CHECK, WRITES_CHECK, GATE_CHECK].contains(name)))
        .then_some(failed)
    }
    let [.., earlier, last] = attempts else {
        return None;
    };
    if earlier.outcome != AttemptOutcome::Retried
        || !matches!(
            last.outcome,
            AttemptOutcome::Running | AttemptOutcome::Failed(FailureKind::Checks)
        )
    {
        return None;
    }
    let model =
        |attempt: &AttemptTiming| attempt.usage.as_ref().and_then(|usage| usage.model.clone());
    if model(earlier) != model(last) {
        return None;
    }
    (failures(earlier)? == failures(last)?).then_some((attempts.len() - 1, attempts.len()))
}

/// The shortest time one of `attempts` ran to the end of its workflow:
/// its agent's run with human waits taken out, then its workflow. `None`
/// when none got that far.
///
/// WHY human waits out: a human answering is off the task's deadline, so
/// it is no measure of what another attempt would take.
pub fn cheapest_attempt_time(attempts: &[AttemptTiming]) -> Option<std::time::Duration> {
    attempts
        .iter()
        .filter_map(|attempt| {
            Some(
                attempt
                    .agent?
                    .saturating_sub(attempt.human_wait)
                    .saturating_add(attempt.workflow?),
            )
        })
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(groups: &[&[&str]]) -> Vec<PlanStep> {
        groups
            .iter()
            .map(|group| PlanStep {
                writes: group.iter().map(|target| (*target).into()).collect(),
                after: Vec::new(),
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

    fn attempt(
        outcome: AttemptOutcome,
        model: &str,
        checks: Vec<ValidationResult>,
    ) -> AttemptTiming {
        AttemptTiming {
            agent: None,
            human_wait: std::time::Duration::ZERO,
            workflow: None,
            checks,
            outcome,
            change_checks: None,
            usage: Some(crate::usage::AttemptUsage {
                model: Some(model.into()),
                ..Default::default()
            }),
            stale: Vec::new(),
            questions: Vec::new(),
            chat_stale: Vec::new(),
            world_version: None,
            assumptions: Vec::new(),
            steers: Vec::new(),
        }
    }

    #[test]
    fn two_attempts_failing_the_same_way_on_one_model_show_no_progress() {
        let same = || {
            vec![
                failed("error[E0308]: mismatched types"),
                failed_named("Tests", "1 failed"),
            ]
        };
        let retried = attempt(AttemptOutcome::Retried, "m", same());
        let first = attempt(AttemptOutcome::Retried, "m", vec![failed("other")]);
        assert_eq!(
            no_progress(&[
                first.clone(),
                retried.clone(),
                attempt(AttemptOutcome::Running, "m", same())
            ]),
            Some((2, 3))
        );
        let ended = attempt(AttemptOutcome::Failed(FailureKind::Checks), "m", same());
        assert_eq!(
            no_progress(&[retried.clone(), ended]),
            Some((1, 2)),
            "read after it ended"
        );
    }

    #[test]
    fn a_change_of_failure_model_or_cause_is_not_a_repeat() {
        let same = || vec![failed("error[E0308]: mismatched types")];
        let retried = attempt(AttemptOutcome::Retried, "m", same());
        let running = |model: &str, checks| attempt(AttemptOutcome::Running, model, checks);
        let cases: Vec<(&str, Vec<AttemptTiming>)> = vec![
            ("one attempt", vec![running("m", same())]),
            (
                "another message",
                vec![retried.clone(), running("m", vec![failed("error[E0425]")])],
            ),
            (
                "one more failed check",
                vec![
                    retried.clone(),
                    running(
                        "m",
                        vec![
                            failed("error[E0308]: mismatched types"),
                            failed_named("Tests", "x"),
                        ],
                    ),
                ],
            ),
            (
                "escalated model",
                vec![retried.clone(), running("stronger", same())],
            ),
            (
                "stale reads",
                vec![
                    attempt(
                        AttemptOutcome::Retried,
                        "m",
                        vec![failed_named(READS_CHECK, "src/a.rs changed")],
                    ),
                    running("m", vec![failed_named(READS_CHECK, "src/a.rs changed")]),
                ],
            ),
            (
                "written files moved on",
                vec![
                    attempt(
                        AttemptOutcome::Retried,
                        "m",
                        vec![failed_named(WRITES_CHECK, "src/a.rs changed")],
                    ),
                    running("m", vec![failed_named(WRITES_CHECK, "src/a.rs changed")]),
                ],
            ),
            (
                "a human refused",
                vec![
                    attempt(
                        AttemptOutcome::Retried,
                        "m",
                        vec![failed_named(GATE_CHECK, "denied")],
                    ),
                    running("m", vec![failed_named(GATE_CHECK, "denied")]),
                ],
            ),
            (
                "nothing failed",
                vec![
                    attempt(AttemptOutcome::Retried, "m", Vec::new()),
                    running("m", Vec::new()),
                ],
            ),
            (
                "earlier not retried",
                vec![
                    attempt(AttemptOutcome::Failed(FailureKind::Agent), "m", same()),
                    running("m", same()),
                ],
            ),
            (
                "last ended otherwise",
                vec![
                    retried.clone(),
                    attempt(AttemptOutcome::Failed(FailureKind::Budget), "m", same()),
                ],
            ),
        ];
        for (case, attempts) in cases {
            assert_eq!(no_progress(&attempts), None, "{case}");
        }
    }

    #[test]
    fn the_cheapest_attempt_time_counts_whole_attempts_without_human_waits() {
        use std::time::Duration;
        let timed = |agent: Option<u64>, wait: u64, workflow: Option<u64>| AttemptTiming {
            agent: agent.map(Duration::from_secs),
            human_wait: Duration::from_secs(wait),
            workflow: workflow.map(Duration::from_secs),
            ..attempt(AttemptOutcome::Retried, "m", Vec::new())
        };
        assert_eq!(cheapest_attempt_time(&[]), None);
        assert_eq!(
            cheapest_attempt_time(&[timed(Some(5), 0, None)]),
            None,
            "an attempt that never reached its workflow is no measure"
        );
        assert_eq!(
            cheapest_attempt_time(&[
                timed(Some(40), 0, Some(20)),
                timed(Some(90), 60, Some(5)),
                timed(Some(1), 0, None),
            ]),
            Some(Duration::from_secs(35))
        );
    }

    fn failed_named(name: &str, message: &str) -> ValidationResult {
        ValidationResult {
            check_name: name.into(),
            ..failed(message)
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
