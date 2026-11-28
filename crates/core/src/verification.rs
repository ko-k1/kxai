//! Verification state: what the system can say a task's change was checked
//! against (ADR-0013, slice AO6).
//!
//! Derived only from the checks the runtime recorded for the task's latest
//! validated attempt, never from an agent's report. A passed check proves
//! nothing beyond what it covers, so a skipped check keeps a change at
//! `PARTIAL` however much else passed.

use std::fmt;

use crate::claims::CLAIMS_CHECK;
use crate::completion_gate::GATE_CHECK;
use crate::dispute::DISPUTE_CHECK;
use crate::review::REVIEW_CHECK;
use crate::snapshot_pins::CommittedFile;
use crate::validation::{ValidationResult, ValidationStatus};

/// The verification model's result states this runtime can derive today.
///
/// Ordered weakest first, so the weakest of several is their `min`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum VerificationState {
    /// A check failed.
    Failed,
    /// Nothing failed, but grounded evidence contradicts itself: a review
    /// finding and the implementer's dispute of it both quote the change.
    ///
    /// WHY just above `Failed`: contradicting evidence is closer to failure
    /// than missing evidence (I-033 design, decision 3).
    Conflict,
    /// No check ran.
    Unverified,
    /// Nothing failed, but a check ran out of time and gave no verdict.
    ///
    /// WHY above `Unverified` and below `Partial`: a check that tried and
    /// could not tell says less than one knowingly not run, but more than
    /// no check at all (I-033 design, decision 3).
    Unknown,
    /// Nothing failed, but some checks were skipped.
    Partial,
    /// Every check ran and passed.
    Verified,
}

impl fmt::Display for VerificationState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Failed => "FAILED",
            Self::Conflict => "CONFLICT",
            Self::Unverified => "UNVERIFIED",
            Self::Unknown => "UNKNOWN",
            Self::Partial => "PARTIAL",
            Self::Verified => "VERIFIED",
        })
    }
}

/// A task's verification state and the checks that decided it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub state: VerificationState,
    /// Checks that failed, in pipeline order.
    pub failed: Vec<String>,
    /// Checks that were skipped, in pipeline order.
    pub skipped: Vec<String>,
}

impl Verification {
    /// The weakest of `parts`, with each failed and skipped check of the
    /// parts that share that state named once; `UNVERIFIED` when there are
    /// none.
    ///
    /// WHY: a split task is only as verified as its least verified child.
    pub fn weakest(parts: &[Verification]) -> Self {
        let Some(state) = parts.iter().map(|part| part.state).min() else {
            return assess(&[]);
        };
        let deciding = parts.iter().filter(|part| part.state == state);
        Self {
            state,
            failed: distinct(deciding.clone().flat_map(|part| &part.failed)),
            skipped: distinct(deciding.flat_map(|part| &part.skipped)),
        }
    }
}

/// `names` without repeats, in first-seen order.
///
/// WHY: sibling sub-tasks run the same pipeline, so their skipped checks
/// repeat; the reader needs each check once.
fn distinct<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut seen = Vec::new();
    for name in names {
        if !seen.contains(name) {
            seen.push(name.clone());
        }
    }
    seen
}

/// The verification state `checks` earn: `FAILED` if one failed, else
/// `CONFLICT` if a review finding stays contested, else `UNKNOWN` if a
/// skipped one ran out of time, else `PARTIAL` if one was
/// skipped, else `VERIFIED`; `UNVERIFIED` when there are none.
///
/// A passed [`GATE_CHECK`] is a human's decision, not evidence, so it is
/// ignored: an approved change keeps the state its checks earned. A refused
/// one counts as failed. A [`REVIEW_CHECK`] that passed or was skipped is a
/// model's opinion, so it is ignored too; a failed one counts, because it
/// rests on a quoted line of the change. A [`CLAIMS_CHECK`] only records
/// the others, so it is ignored.
pub fn assess(checks: &[ValidationResult]) -> Verification {
    let evidence: Vec<_> = checks
        .iter()
        .filter(|check| {
            let decision =
                check.check_name == GATE_CHECK && check.status == ValidationStatus::Passed;
            let opinion =
                check.check_name == REVIEW_CHECK && check.status != ValidationStatus::Failed;
            // WHY: claims record what the other checks found; counting them
            // would count those checks twice, or a review as proof.
            let record = check.check_name == CLAIMS_CHECK;
            !(decision || opinion || record)
        })
        .collect();
    let checks = evidence.as_slice();
    let named = |status| {
        checks
            .iter()
            .filter(|check| check.status == status)
            .map(|check| check.check_name.clone())
            .collect::<Vec<_>>()
    };
    let failed = named(ValidationStatus::Failed);
    let skipped = named(ValidationStatus::Skipped);
    let state = if checks.is_empty() {
        VerificationState::Unverified
    } else if !failed.is_empty() {
        VerificationState::Failed
    } else if checks.iter().any(|check| check.check_name == DISPUTE_CHECK) {
        // WHY the check alone: it is recorded only when a review finding and
        // the implementer's dispute both quote the change, so both sides
        // stand on evidence and neither outweighs the other.
        VerificationState::Conflict
    } else if checks
        .iter()
        .any(|check| check.status == ValidationStatus::Skipped && check.timed_out())
    {
        // WHY only a timed-out run: it is the one skip the runtime records
        // as "tried, no verdict"; a check turned off or unavailable was
        // knowingly not run, which is `PARTIAL`.
        VerificationState::Unknown
    } else if !skipped.is_empty() {
        VerificationState::Partial
    } else {
        VerificationState::Verified
    };
    Verification {
        state,
        failed,
        skipped,
    }
}

/// The paths of `committed` whose content changed since the commit:
/// `current` maps a path to the hash it holds now, `None` when it is gone.
/// A path `current` does not name is not judged.
///
/// WHY any change counts, whoever made it: the verification was of that
/// content, so a later task, a chat turn, or an outside edit all leave it
/// unverified (I-033 design, decision 4).
pub fn stale(
    committed: &[CommittedFile],
    current: &std::collections::HashMap<String, Option<String>>,
) -> Vec<String> {
    committed
        .iter()
        .filter(|file| current.get(&file.path).is_some_and(|now| *now != file.hash))
        .map(|file| file.path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, status: ValidationStatus) -> ValidationResult {
        ValidationResult {
            check_name: name.into(),
            status,
            is_hard: true,
            message: None,
            run: None,
        }
    }

    #[test]
    fn checks_decide_the_state() {
        use ValidationStatus::{Failed, Passed, Skipped};
        let cases: &[(&[(&str, ValidationStatus)], VerificationState)] = &[
            (&[], VerificationState::Unverified),
            (
                &[("TypeCheck", Passed), ("Tests", Passed)],
                VerificationState::Verified,
            ),
            (
                &[("UTF-8", Passed), ("Tests", Skipped)],
                VerificationState::Partial,
            ),
            (
                &[("Tests", Skipped), ("TypeCheck", Failed)],
                VerificationState::Failed,
            ),
            (&[("Tests", Skipped)], VerificationState::Partial),
        ];
        for (checks, expected) in cases {
            let checks: Vec<_> = checks
                .iter()
                .map(|(name, status)| check(name, *status))
                .collect();
            assert_eq!(assess(&checks).state, *expected, "{checks:?}");
        }
    }

    fn timed_out(name: &str) -> ValidationResult {
        ValidationResult::skipped(name, false, "did not finish within 300s; not a verdict")
            .with_run(crate::validation::CheckRun::new(
                std::time::Duration::from_secs(300),
                true,
            ))
    }

    #[test]
    fn a_check_that_ran_out_of_time_makes_the_state_unknown() {
        let passed = check("TypeCheck", ValidationStatus::Passed);
        let skipped = check("Lint", ValidationStatus::Skipped);
        let unknown = assess(&[passed.clone(), timed_out("Tests")]);
        assert_eq!(unknown.state, VerificationState::Unknown);
        assert_eq!(unknown.state.to_string(), "UNKNOWN");
        assert_eq!(unknown.skipped, ["Tests"]);
        assert_eq!(
            assess(&[skipped.clone(), timed_out("Tests")]).state,
            VerificationState::Unknown,
            "a timeout says less than a check knowingly not run"
        );
        assert_eq!(
            assess(&[
                timed_out("Tests"),
                check("TypeCheck", ValidationStatus::Failed)
            ])
            .state,
            VerificationState::Failed
        );
        assert_eq!(
            assess(&[passed, skipped]).state,
            VerificationState::Partial,
            "a skip without a timed-out run stays partial"
        );
    }

    fn contested() -> ValidationResult {
        ValidationResult::skipped(
            crate::dispute::DISPUTE_CHECK,
            false,
            "criterion contested: the tests run on every push — reviewer …; implementer …",
        )
    }

    #[test]
    fn only_committed_files_whose_content_changed_are_stale() {
        let file = |path: &str, hash: Option<&str>| CommittedFile {
            path: path.into(),
            hash: hash.map(str::to_owned),
        };
        let committed = [
            file("src/same.rs", Some("a")),
            file("src/edited.rs", Some("b")),
            file("src/removed.rs", Some("c")),
            file("src/deleted.rs", None),
            file("src/recreated.rs", None),
            file("src/unread.rs", Some("d")),
        ];
        let current = std::collections::HashMap::from([
            ("src/same.rs".to_owned(), Some("a".to_owned())),
            ("src/edited.rs".to_owned(), Some("b2".to_owned())),
            ("src/removed.rs".to_owned(), None),
            ("src/deleted.rs".to_owned(), None),
            ("src/recreated.rs".to_owned(), Some("e".to_owned())),
        ]);
        assert_eq!(
            stale(&committed, &current),
            ["src/edited.rs", "src/removed.rs", "src/recreated.rs"]
        );
    }

    #[test]
    fn a_contested_finding_makes_the_state_conflict() {
        let passed = check("Tests", ValidationStatus::Passed);
        let conflict = assess(&[passed.clone(), contested()]);
        assert_eq!(conflict.state, VerificationState::Conflict);
        assert_eq!(conflict.state.to_string(), "CONFLICT");
        assert_eq!(
            assess(&[timed_out("Tests"), contested()]).state,
            VerificationState::Conflict,
            "contradicting evidence outranks a missing verdict"
        );
        assert_eq!(
            assess(&[contested(), check("TypeCheck", ValidationStatus::Failed)]).state,
            VerificationState::Failed
        );
        let approved = check(crate::completion_gate::GATE_CHECK, ValidationStatus::Passed);
        assert_eq!(
            assess(&[passed, approved, contested()]).state,
            VerificationState::Conflict,
            "a human's approval settles the merge, not the evidence"
        );
    }

    #[test]
    fn the_states_order_weakest_first() {
        use VerificationState::*;
        assert!(
            Failed < Conflict
                && Conflict < Unverified
                && Unverified < Unknown
                && Unknown < Partial
                && Partial < Verified
        );
        let split = [assess(&[contested()]), assess(&[timed_out("Tests")])];
        assert_eq!(Verification::weakest(&split).state, Conflict);
        let parts = [
            assess(&[timed_out("Tests")]),
            assess(&[check("Lint", ValidationStatus::Skipped)]),
        ];
        assert_eq!(Verification::weakest(&parts).state, Unknown);
    }

    #[test]
    fn an_assessment_names_the_failed_and_skipped_checks() {
        let verification = assess(&[
            check("UTF-8", ValidationStatus::Passed),
            check("TypeCheck", ValidationStatus::Skipped),
            check("Tests", ValidationStatus::Skipped),
        ]);
        assert_eq!(verification.skipped, ["TypeCheck", "Tests"]);
        assert!(verification.failed.is_empty());
    }

    #[test]
    fn recorded_claims_never_move_the_state() {
        assert_eq!(
            assess(&[check(CLAIMS_CHECK, ValidationStatus::Passed)]).state,
            VerificationState::Unverified
        );
        assert_eq!(
            assess(&[
                check("Tests", ValidationStatus::Skipped),
                check(CLAIMS_CHECK, ValidationStatus::Passed),
            ])
            .state,
            VerificationState::Partial
        );
    }

    #[test]
    fn a_review_never_raises_the_state_and_a_grounded_unmet_fails() {
        let passed = [
            check("Tests", ValidationStatus::Skipped),
            check(REVIEW_CHECK, ValidationStatus::Passed),
        ];
        assert_eq!(assess(&passed).state, VerificationState::Partial);
        assert_eq!(
            assess(&[check(REVIEW_CHECK, ValidationStatus::Passed)]).state,
            VerificationState::Unverified,
            "a review alone verifies nothing"
        );
        assert_eq!(
            assess(&[
                check("Tests", ValidationStatus::Passed),
                check(REVIEW_CHECK, ValidationStatus::Skipped),
            ])
            .state,
            VerificationState::Verified,
            "a review that could not run leaves the checks' state"
        );
        let unmet = assess(&[
            check("Tests", ValidationStatus::Passed),
            check(REVIEW_CHECK, ValidationStatus::Failed),
        ]);
        assert_eq!(unmet.state, VerificationState::Failed);
        assert_eq!(unmet.failed, [REVIEW_CHECK]);
    }

    #[test]
    fn an_approval_is_no_evidence_and_a_refusal_fails() {
        let approved = [
            check("Tests", ValidationStatus::Skipped),
            check(GATE_CHECK, ValidationStatus::Passed),
        ];
        assert_eq!(assess(&approved).state, VerificationState::Partial);
        assert_eq!(
            assess(&[check(GATE_CHECK, ValidationStatus::Passed)]).state,
            VerificationState::Unverified
        );
        let refused = assess(&[check(GATE_CHECK, ValidationStatus::Failed)]);
        assert_eq!(refused.state, VerificationState::Failed);
        assert_eq!(refused.failed, [GATE_CHECK]);
    }

    fn partial_twice() -> Verification {
        assess(&[
            check("Lint", ValidationStatus::Skipped),
            check("Tests", ValidationStatus::Skipped),
        ])
    }

    #[test]
    fn the_weakest_part_decides_and_names_its_checks() {
        let verified = assess(&[check("TypeCheck", ValidationStatus::Passed)]);
        let partial = assess(&[check("Tests", ValidationStatus::Skipped)]);
        let unverified = assess(&[]);

        assert_eq!(
            Verification::weakest(&[verified.clone(), partial.clone()]),
            partial
        );
        assert_eq!(
            Verification::weakest(&[partial, unverified.clone(), verified]).state,
            VerificationState::Unverified
        );
        assert_eq!(Verification::weakest(&[]), unverified);
        assert_eq!(
            Verification::weakest(&[partial_twice(), partial_twice()]).skipped,
            ["Lint", "Tests"],
            "siblings that skipped the same checks name each once"
        );
        assert!(VerificationState::Failed < VerificationState::Unverified);
        assert_eq!(VerificationState::Partial.to_string(), "PARTIAL");
    }
}
