//! Acceptance criteria the system checks itself (ADR-0013, AO6; I-032).
//!
//! A criterion whose whole text is one of a few fixed forms is checkable; any
//! other criterion is prose, read by a reviewer or a person. The outcomes of
//! a task's checkable criteria become one soft [`CRITERIA_CHECK`], so a
//! criterion the change does not meet sends it back to the implementer, and
//! one the system could not check keeps the task below `VERIFIED`.
//!
//! This module only parses and decides; running the commands that gather
//! the evidence belongs to the validation pipeline.

use crate::validation::ValidationResult;

/// The name of the check the system's criterion outcomes are recorded under.
pub const CRITERIA_CHECK: &str = "Criteria";

/// The prefix of a criterion naming a Rust test that must exist and pass.
const TEST_PREFIX: &str = "test:";

/// What a checkable criterion asks the system to confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkable {
    /// A Rust test whose full path is the name, or ends in `::name`, exists,
    /// is not ignored, and passed.
    Test(String),
}

/// The form `criterion` takes, or `None` when it is prose.
///
/// WHY the whole text and an exact prefix: a criterion the system reads
/// wrongly would give a false verdict, so anything short of the form stays
/// prose rather than being guessed at.
pub fn parse(criterion: &str) -> Option<Checkable> {
    let name = criterion.trim().strip_prefix(TEST_PREFIX)?.trim();
    (!name.is_empty() && !name.contains(char::is_whitespace))
        .then(|| Checkable::Test(name.to_owned()))
}

/// Each checkable criterion of `criteria`, with its text, in order.
pub fn checkable(criteria: &[String]) -> Vec<(String, Checkable)> {
    criteria
        .iter()
        .filter_map(|criterion| Some((criterion.trim().to_owned(), parse(criterion)?)))
        .collect()
}

/// How many of `criteria` the system checks itself.
pub fn count(criteria: &[String]) -> usize {
    criteria
        .iter()
        .filter(|criterion| parse(criterion).is_some())
        .count()
}

/// What the system found for one checkable criterion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Met,
    /// The change does not meet it; the reason says what was found.
    Unmet(String),
    /// The evidence could not be gathered; the reason says why. Not a
    /// verdict on the change.
    Unchecked(String),
}

/// The test names in libtest's `--list` output: every line `<name>: test`.
///
/// WHY only `: test` lines: benchmarks end in `: bench`, and cargo adds
/// summary lines (doc-test timing, counts) that name no test.
pub fn listed_tests(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| line.trim_end().strip_suffix(": test"))
        .map(str::to_owned)
        .collect()
}

/// Whether the test `name` passed, given every listed test and the ignored
/// ones, when the whole suite (`Tests`) passed.
///
/// WHY a passed suite is enough: `cargo test` runs every test it lists that
/// is not ignored, so a listed, not-ignored test in a passing suite passed.
pub fn test_outcome(name: &str, listed: &[String], ignored: &[String]) -> Outcome {
    let suffix = format!("::{name}");
    let matches = |test: &&String| test.as_str() == name || test.ends_with(&suffix);
    let found: Vec<&String> = listed.iter().filter(matches).collect();
    if found.is_empty() {
        return Outcome::Unmet(format!("no test is named `{name}`"));
    }
    if found.iter().all(|test| ignored.contains(test)) {
        return Outcome::Unmet(format!("the test `{name}` is ignored, so it never ran"));
    }
    Outcome::Met
}

/// Every one of `criteria` unchecked for `reason`.
pub fn all_unchecked(criteria: &[(String, Checkable)], reason: &str) -> Vec<(String, Outcome)> {
    criteria
        .iter()
        .map(|(text, _)| (text.clone(), Outcome::Unchecked(reason.to_owned())))
        .collect()
}

/// The [`CRITERIA_CHECK`] `outcomes` earn, or `None` when there are none.
///
/// Any unmet criterion fails it; otherwise any unchecked one skips it;
/// otherwise it passes. It is soft: a failure rejects the change and the
/// retry gets the message, as a failed `Tests` does.
pub fn check(outcomes: &[(String, Outcome)]) -> Option<ValidationResult> {
    if outcomes.is_empty() {
        return None;
    }
    let mut met = Vec::new();
    let mut unmet = Vec::new();
    let mut unchecked = Vec::new();
    for (text, outcome) in outcomes {
        match outcome {
            Outcome::Met => met.push(format!("`{text}`")),
            Outcome::Unmet(reason) => unmet.push(format!("`{text}` ({reason})")),
            Outcome::Unchecked(reason) => unchecked.push(format!("`{text}` ({reason})")),
        }
    }
    let mut parts = Vec::new();
    for (label, items) in [
        ("unmet", &unmet),
        ("not checked", &unchecked),
        ("met", &met),
    ] {
        if !items.is_empty() {
            parts.push(format!("{label}: {}", items.join(", ")));
        }
    }
    let message = parts.join("; ");
    Some(if !unmet.is_empty() {
        ValidationResult::failed(CRITERIA_CHECK, false, message)
    } else if !unchecked.is_empty() {
        ValidationResult::skipped(CRITERIA_CHECK, false, message)
    } else {
        let mut passed = ValidationResult::passed(CRITERIA_CHECK, false);
        passed.message = Some(message);
        passed
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validation::ValidationStatus;
    use crate::verification::{VerificationState, assess};

    fn test(name: &str) -> Checkable {
        Checkable::Test(name.into())
    }

    #[test]
    fn only_the_whole_test_form_is_checkable() {
        let cases: &[(&str, Option<Checkable>)] = &[
            ("test: tests::adds", Some(test("tests::adds"))),
            ("  test:adds  ", Some(test("adds"))),
            ("test: it_adds", Some(test("it_adds"))),
            ("test:", None),
            ("test:   ", None),
            ("test: adds and subtracts", None),
            ("Test: adds", None),
            ("the test adds passes", None),
            ("parse returns Err on empty input", None),
            ("tests: adds", None),
        ];
        for (criterion, expected) in cases {
            assert_eq!(&parse(criterion), expected, "{criterion:?}");
        }
    }

    #[test]
    fn checkable_keeps_order_and_text_and_skips_prose() {
        let criteria = vec![
            "parse returns Err on empty input".to_owned(),
            " test: tests::adds ".to_owned(),
            "test: it_adds".to_owned(),
        ];
        assert_eq!(
            checkable(&criteria),
            [
                ("test: tests::adds".to_owned(), test("tests::adds")),
                ("test: it_adds".to_owned(), test("it_adds")),
            ]
        );
        assert_eq!(count(&criteria), 2);
        assert_eq!(count(&criteria[..1]), 0);
    }

    /// Captured from `cargo test --quiet -- --list` on a library with unit,
    /// integration, ignored, and doc tests (cargo 1.9x, 2026-11-18).
    const LIST: &str = "tests::adds: test\n\
        tests::inner::adds: test\n\
        tests::slow_adds: test\n\
        it_adds: test\n\
        src/lib.rs - add (line 1): test\n\
        bench_adds: bench\n\
        all doctests ran in 0.27s; merged doctests compilation took 0.26s\n";

    #[test]
    fn listed_tests_are_the_test_lines_only() {
        assert_eq!(
            listed_tests(LIST),
            [
                "tests::adds",
                "tests::inner::adds",
                "tests::slow_adds",
                "it_adds",
                "src/lib.rs - add (line 1)",
            ]
        );
    }

    #[test]
    fn a_test_is_met_by_its_full_path_or_a_path_suffix() {
        let listed = listed_tests(LIST);
        let ignored = vec!["tests::slow_adds".to_owned()];
        for name in ["tests::adds", "adds", "inner::adds", "it_adds"] {
            assert_eq!(
                test_outcome(name, &listed, &ignored),
                Outcome::Met,
                "{name}"
            );
        }
    }

    #[test]
    fn a_missing_partial_or_ignored_test_is_unmet() {
        let listed = listed_tests(LIST);
        let ignored = vec!["tests::slow_adds".to_owned()];
        assert_eq!(
            test_outcome("subtracts", &listed, &ignored),
            Outcome::Unmet("no test is named `subtracts`".into())
        );
        // A name must match whole path segments, not the end of one.
        assert!(matches!(
            test_outcome("dds", &listed, &ignored),
            Outcome::Unmet(_)
        ));
        assert!(matches!(
            test_outcome("tests::", &listed, &ignored),
            Outcome::Unmet(_)
        ));
        assert_eq!(
            test_outcome("slow_adds", &listed, &ignored),
            Outcome::Unmet("the test `slow_adds` is ignored, so it never ran".into())
        );
    }

    fn outcome(text: &str, outcome: Outcome) -> (String, Outcome) {
        (text.to_owned(), outcome)
    }

    #[test]
    fn no_checkable_criterion_records_no_check() {
        assert_eq!(check(&[]), None);
    }

    #[test]
    fn every_criterion_met_passes_and_names_them() {
        let result = check(&[outcome("test: adds", Outcome::Met)]).unwrap();
        assert_eq!(result.check_name, CRITERIA_CHECK);
        assert_eq!(result.status, ValidationStatus::Passed);
        assert!(!result.is_hard);
        assert_eq!(result.message.as_deref(), Some("met: `test: adds`"));
        assert_eq!(assess(&[result]).state, VerificationState::Verified);
    }

    #[test]
    fn an_unmet_criterion_fails_softly_whatever_else_holds() {
        let result = check(&[
            outcome("test: adds", Outcome::Met),
            outcome(
                "test: gone",
                Outcome::Unmet("no test is named `gone`".into()),
            ),
            outcome(
                "test: later",
                Outcome::Unchecked("`Tests` was skipped".into()),
            ),
        ])
        .unwrap();
        assert_eq!(result.status, ValidationStatus::Failed);
        assert!(!result.is_hard);
        assert_eq!(
            result.message.as_deref(),
            Some(
                "unmet: `test: gone` (no test is named `gone`); \
                 not checked: `test: later` (`Tests` was skipped); met: `test: adds`"
            )
        );
        assert_eq!(assess(&[result]).state, VerificationState::Failed);
    }

    #[test]
    fn an_unchecked_criterion_skips_the_check_so_the_task_is_partial() {
        let criteria = checkable(&["test: adds".to_owned()]);
        let result = check(&all_unchecked(&criteria, "`Tests` was skipped")).unwrap();
        assert_eq!(result.status, ValidationStatus::Skipped);
        assert_eq!(
            result.message.as_deref(),
            Some("not checked: `test: adds` (`Tests` was skipped)")
        );
        assert_eq!(assess(&[result]).state, VerificationState::Partial);
    }
}
