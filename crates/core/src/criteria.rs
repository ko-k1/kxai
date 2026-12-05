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

/// What a checkable criterion asks the system to confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkable {
    /// A Rust test whose full path is the name, or ends in `::name`, exists,
    /// is not ignored, and passed.
    Test(String),
    /// The project path exists after the change.
    File(String),
    /// The project path does not exist after the change.
    NoFile(String),
    /// After the change, the Rust file declares a public, non-test item
    /// whose path within the file is `item` or ends in `::item`.
    Pub { file: String, item: String },
}

/// Reads what follows a form's prefix, or `None` when it does not fit.
type FormParser = fn(&str) -> Option<Checkable>;

/// The form `criterion` takes, or `None` when it is prose.
///
/// WHY the whole text and an exact prefix: a criterion the system reads
/// wrongly would give a false verdict, so anything short of the form stays
/// prose rather than being guessed at.
pub fn parse(criterion: &str) -> Option<Checkable> {
    let criterion = criterion.trim();
    // WHY `no file:` first: `file:` is not its prefix, but keeping the
    // longer form first keeps that true if forms are added.
    let forms: [(&str, FormParser); 4] = [
        ("test:", |rest| Some(Checkable::Test(word(rest)?))),
        ("no file:", |rest| Some(Checkable::NoFile(word(rest)?))),
        ("file:", |rest| Some(Checkable::File(word(rest)?))),
        ("pub:", |rest| {
            let (file, item) = word(rest)?
                .split_once("::")
                .map(|(f, i)| (f.to_owned(), i.to_owned()))?;
            (file.ends_with(".rs") && !item.is_empty() && !item.starts_with(':'))
                .then_some(Checkable::Pub { file, item })
        }),
    ];
    forms
        .iter()
        .find_map(|(prefix, form)| form(criterion.strip_prefix(prefix)?))
}

/// `text` trimmed, when it is one non-empty word.
fn word(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && !text.contains(char::is_whitespace)).then(|| text.to_owned())
}

/// Whether `path`, a `::`-separated path, is `name` or ends in `::name`.
fn names(path: &str, name: &str) -> bool {
    path == name
        || path
            .strip_suffix(name)
            .is_some_and(|rest| rest.ends_with("::"))
}

/// Reads the public, non-test items a Rust source declares.
///
/// WHY a trait: reading Rust items takes the semantic parser, which only
/// `koteli-application` may use; the validation pipeline that holds the
/// checkout receives it from there.
pub trait PublicItems: Send + Sync {
    /// Each public, non-test item's path within the file (inline modules,
    /// then the owning type for an associated item, then its name); `None`
    /// when `source` could not be read as Rust at all.
    fn public_items(&self, source: &str) -> Option<Vec<String>>;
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
    let found: Vec<&String> = listed.iter().filter(|test| names(test, name)).collect();
    if found.is_empty() {
        return Outcome::Unmet(format!("no test is named `{name}`"));
    }
    if found.iter().all(|test| ignored.contains(test)) {
        return Outcome::Unmet(format!("the test `{name}` is ignored, so it never ran"));
    }
    Outcome::Met
}

/// The outcome of a `test:` criterion naming one of `failing`, or `None`
/// when it names none of them.
///
/// WHY (I-085 S2): `Tests` passes over tests that already failed without
/// the change, so a passing suite no longer means every listed test
/// passed ([`test_outcome`]); a criterion naming one that failed is unmet.
pub fn failing_test_outcome(name: &str, failing: &[String]) -> Option<Outcome> {
    failing.iter().any(|test| names(test, name)).then(|| {
        Outcome::Unmet(format!(
            "the test `{name}` failed (it fails without this change too)"
        ))
    })
}

/// Whether a `file:` (`wanted` true) or `no file:` criterion for `path`
/// holds, given whether the path exists after the change.
pub fn file_outcome(path: &str, wanted: bool, exists: bool) -> Outcome {
    match (wanted, exists) {
        (true, true) | (false, false) => Outcome::Met,
        (true, false) => Outcome::Unmet(format!("`{path}` does not exist after the change")),
        (false, true) => Outcome::Unmet(format!("`{path}` still exists after the change")),
    }
}

/// Whether a `pub:` criterion holds, given the file's public items after the
/// change (`None` when the file does not exist).
pub fn pub_outcome(file: &str, item: &str, items: Option<&[String]>) -> Outcome {
    match items {
        None => Outcome::Unmet(format!("`{file}` does not exist after the change")),
        Some(items) if items.iter().any(|path| names(path, item)) => Outcome::Met,
        Some(_) => Outcome::Unmet(format!("`{file}` declares no public item `{item}`")),
    }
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
    fn only_whole_forms_are_checkable() {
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
            (
                "file: src/new.rs",
                Some(Checkable::File("src/new.rs".into())),
            ),
            (
                "no file: src/old.rs",
                Some(Checkable::NoFile("src/old.rs".into())),
            ),
            ("file: two words.rs", None),
            ("no file:", None),
            (
                "pub: src/lib.rs::parse",
                Some(Checkable::Pub {
                    file: "src/lib.rs".into(),
                    item: "parse".into(),
                }),
            ),
            (
                "pub: src/parse.rs::Parser::new",
                Some(Checkable::Pub {
                    file: "src/parse.rs".into(),
                    item: "Parser::new".into(),
                }),
            ),
            ("pub: src/lib.rs", None),
            ("pub: src/lib.rs::", None),
            ("pub: src/lib.rs:::parse", None),
            ("pub: README.md::parse", None),
            ("pub: src/lib.rs::parse returns Err", None),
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

    #[test]
    fn a_test_that_failed_is_unmet_though_the_suite_passed() {
        let failing = vec!["tests::adds".to_owned()];
        assert_eq!(
            failing_test_outcome("adds", &failing),
            Some(Outcome::Unmet(
                "the test `adds` failed (it fails without this change too)".into()
            ))
        );
        assert!(failing_test_outcome("tests::adds", &failing).is_some());
        assert_eq!(failing_test_outcome("dds", &failing), None);
        assert_eq!(failing_test_outcome("subtracts", &failing), None);
        assert_eq!(failing_test_outcome("adds", &[]), None);
    }

    #[test]
    fn a_file_criterion_holds_only_when_existence_matches() {
        assert_eq!(file_outcome("src/new.rs", true, true), Outcome::Met);
        assert_eq!(file_outcome("src/old.rs", false, false), Outcome::Met);
        assert_eq!(
            file_outcome("src/new.rs", true, false),
            Outcome::Unmet("`src/new.rs` does not exist after the change".into())
        );
        assert_eq!(
            file_outcome("src/old.rs", false, true),
            Outcome::Unmet("`src/old.rs` still exists after the change".into())
        );
    }

    #[test]
    fn a_pub_criterion_needs_a_public_item_by_path_or_path_suffix() {
        let items = vec!["parse".to_owned(), "inner::Parser::new".to_owned()];
        for item in ["parse", "Parser::new", "inner::Parser::new", "new"] {
            assert_eq!(
                pub_outcome("src/lib.rs", item, Some(&items)),
                Outcome::Met,
                "{item}"
            );
        }
        assert_eq!(
            pub_outcome("src/lib.rs", "arse", Some(&items)),
            Outcome::Unmet("`src/lib.rs` declares no public item `arse`".into())
        );
        assert_eq!(
            pub_outcome("src/gone.rs", "parse", None),
            Outcome::Unmet("`src/gone.rs` does not exist after the change".into())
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
