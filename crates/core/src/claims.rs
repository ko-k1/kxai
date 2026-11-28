//! A claim per acceptance criterion (I-070 S2): what the runtime can say
//! holds for each criterion of a task, and on what evidence.
//!
//! A claim is `proven` only by a check the system ran: the criterion's
//! [`crate::criteria`] form passed, or the change adds a test named for it
//! (`criterion_<n>_…`) and the `Tests` check passed. A reviewer's `met` makes
//! it `reviewed`, which is never proof; a grounded `unmet` makes it
//! `refuted`. The [`CLAIMS_CHECK`] records them and judges nothing, so
//! [`crate::verification::assess`] ignores it.

use koteli_shared::event::{ChangeType, FileChange};

use crate::criteria::{self, CRITERIA_CHECK};
use crate::review::{Finding, Verdict};
use crate::validation::{ValidationResult, ValidationStatus};

/// The name of the check that records a task's claims.
pub const CLAIMS_CHECK: &str = "Claims";

/// How a finding's reason starts when the falsifier, not the review, found
/// the criterion unmet (I-070 S3).
pub const FALSIFIER_REASON: &str = "falsifier: ";

/// The check whose pass proves a criterion's named test.
const TESTS_CHECK: &str = "Tests";

/// What holds for one criterion, strongest last but [`ClaimState::Refuted`],
/// which outranks every other when claims are merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClaimState {
    /// Nothing checked it.
    Unchecked,
    /// A model found it met: a decision, not evidence.
    Reviewed,
    /// A check the system ran covers it and passed.
    Proven,
    /// A system check, or a finding quoting the change, says it does not hold.
    Refuted,
}

impl ClaimState {
    /// The word the report and the check message use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unchecked => "unchecked",
            Self::Reviewed => "reviewed",
            Self::Proven => "proven",
            Self::Refuted => "refuted",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        [Self::Unchecked, Self::Reviewed, Self::Proven, Self::Refuted]
            .into_iter()
            .find(|state| state.as_str() == word)
    }
}

/// One criterion's claim: its number in the brief (from 1), its state, and
/// its rendered line, `<n>. <state>[ (<evidence>)]: <criterion>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub number: usize,
    pub state: ClaimState,
    pub line: String,
}

impl Claim {
    fn new(number: usize, state: ClaimState, evidence: Option<String>, criterion: &str) -> Self {
        let evidence = evidence.map_or_else(String::new, |evidence| format!(" ({evidence})"));
        Self {
            number,
            state,
            line: format!("{number}. {}{evidence}: {criterion}", state.as_str()),
        }
    }
}

/// The test-name prefix that ties a test to criterion `number`.
pub fn test_prefix(number: usize) -> String {
    format!("criterion_{number}_")
}

/// The claims for `criteria`, from one attempt's `changes`, its recorded
/// `checks`, and the review's grounded `findings` (empty when none ran).
pub fn claims(
    criteria: &[String],
    changes: &[FileChange],
    checks: &[ValidationResult],
    findings: &[Finding],
) -> Vec<Claim> {
    let status = |name: &str| {
        checks
            .iter()
            .find(|check| check.check_name == name)
            .map(|check| (check.status, check.message.as_deref().unwrap_or("")))
    };
    let tests_passed = matches!(status(TESTS_CHECK), Some((ValidationStatus::Passed, _)));
    let criteria_check = status(CRITERIA_CHECK);
    criteria
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let number = index + 1;
            if criteria::parse(text).is_some() {
                let (state, evidence) = form_claim(text, criteria_check);
                return Claim::new(number, state, evidence, text);
            }
            let finding = findings.iter().find(|finding| finding.criterion == *text);
            if let Some(finding) = finding.filter(|finding| finding.verdict == Verdict::Unmet) {
                let who = match &finding.reason {
                    Some(reason) if reason.starts_with(FALSIFIER_REASON) => "falsifier",
                    _ => "review",
                };
                let evidence = match (&finding.file, &finding.quote) {
                    (Some(file), Some(quote)) => format!("{who} quotes {file}: `{quote}`"),
                    _ => "review found it unmet".into(),
                };
                return Claim::new(number, ClaimState::Refuted, Some(evidence), text);
            }
            if let Some(test) = named_test(number, changes).filter(|_| tests_passed) {
                return Claim::new(
                    number,
                    ClaimState::Proven,
                    Some(format!("test {test}")),
                    text,
                );
            }
            if finding.is_some_and(|finding| finding.verdict == Verdict::Met) {
                return Claim::new(number, ClaimState::Reviewed, None, text);
            }
            Claim::new(number, ClaimState::Unchecked, None, text)
        })
        .collect()
}

/// A form criterion's claim from the `Criteria` check, whose message lists
/// its criteria under `unmet: `, `not checked: `, then `met: `, each in
/// backticks.
fn form_claim(text: &str, check: Option<(ValidationStatus, &str)>) -> (ClaimState, Option<String>) {
    let Some((_, message)) = check else {
        return (ClaimState::Unchecked, None);
    };
    let quoted = format!("`{text}`");
    // WHY from the last label: `met` is listed last, and "unmet: " ends in
    // "met: " too.
    let met = match message.rfind("; met: ") {
        Some(at) => &message[at..],
        None if message.starts_with("met: ") => message,
        None => "",
    };
    if met.contains(&quoted) {
        return (
            ClaimState::Proven,
            Some("the system's Criteria check".into()),
        );
    }
    let unmet = message.strip_prefix("unmet: ").unwrap_or("");
    if unmet
        .split("; not checked: ")
        .next()
        .unwrap_or("")
        .contains(&quoted)
    {
        return (
            ClaimState::Refuted,
            Some("the system's Criteria check".into()),
        );
    }
    (ClaimState::Unchecked, None)
}

/// The first test the change writes for criterion `number`, as
/// `<path>::<function>`.
fn named_test(number: usize, changes: &[FileChange]) -> Option<String> {
    let needle = format!("fn {}", test_prefix(number));
    changes
        .iter()
        .filter(|change| change.change_type != ChangeType::Delete && change.path.ends_with(".rs"))
        .find_map(|change| {
            let text = std::str::from_utf8(&change.new_content).ok()?;
            let at = text.find(&needle)? + "fn ".len();
            let name: String = text[at..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            Some(format!("{}::{name}", change.path))
        })
}

/// The [`CLAIMS_CHECK`] recording `claims`, or `None` when there are none.
///
/// It always passes: it records what the other checks found, and judges
/// nothing itself.
pub fn check(claims: &[Claim]) -> Option<ValidationResult> {
    if claims.is_empty() {
        return None;
    }
    let mut result = ValidationResult::passed(CLAIMS_CHECK, false);
    let lines: Vec<&str> = claims.iter().map(|claim| claim.line.as_str()).collect();
    result.message = Some(lines.join("\n"));
    Some(result)
}

/// The claims a [`CLAIMS_CHECK`] message records; lines it cannot read are
/// left out.
pub fn parse(message: &str) -> Vec<Claim> {
    message
        .lines()
        .filter_map(|line| {
            let (number, rest) = line.split_once(". ")?;
            let word: String = rest
                .chars()
                .take_while(|c| c.is_ascii_lowercase())
                .collect();
            Some(Claim {
                number: number.parse().ok()?,
                state: ClaimState::parse(&word)?,
                line: line.to_string(),
            })
        })
        .collect()
}

/// One claim per criterion from several attempts' or sub-tasks' claims: the
/// strongest state wins, and a refutation outranks every proof.
///
/// WHY: each sub-task of a coordinated task records claims for the whole
/// brief, and only the tester's change holds the criterion's test.
pub fn merge(sets: impl IntoIterator<Item = Vec<Claim>>) -> Vec<Claim> {
    let mut merged: Vec<Claim> = Vec::new();
    for claim in sets.into_iter().flatten() {
        match merged.iter_mut().find(|kept| kept.number == claim.number) {
            Some(kept) if claim.state > kept.state => *kept = claim,
            Some(_) => {}
            None => merged.push(claim),
        }
    }
    merged.sort_by_key(|claim| claim.number);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str, content: &str) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: None,
            new_content: content.as_bytes().to_vec(),
            change_type: ChangeType::Create,
        }
    }

    fn checked(name: &str, status: ValidationStatus, message: &str) -> ValidationResult {
        ValidationResult {
            check_name: name.into(),
            status,
            is_hard: false,
            message: Some(message.into()),
            run: None,
        }
    }

    fn finding(criterion: &str, verdict: Verdict, quote: Option<&str>) -> Finding {
        Finding {
            criterion: criterion.into(),
            verdict,
            file: quote.map(|_| "src/lib.rs".into()),
            quote: quote.map(Into::into),
            reason: None,
        }
    }

    const TEST: &str = "#[test]\nfn criterion_1_rejects_empty() {}\nfn criterion_11_x() {}";

    #[test]
    fn a_criterion_is_proven_only_by_a_passing_check_that_covers_it() {
        let criteria = vec![
            "empty input is an error".to_string(),
            "test: parse::tests::empty".to_string(),
            "output is sorted".to_string(),
            "nothing else changes".to_string(),
        ];
        let changes = [change("tests/koteli_parse.rs", TEST)];
        let checks = [
            checked(TESTS_CHECK, ValidationStatus::Passed, ""),
            checked(
                CRITERIA_CHECK,
                ValidationStatus::Passed,
                "met: `test: parse::tests::empty`",
            ),
        ];
        let findings = [
            finding("empty input is an error", Verdict::Met, None),
            finding("output is sorted", Verdict::Met, None),
        ];

        let lines: Vec<String> = claims(&criteria, &changes, &checks, &findings)
            .into_iter()
            .map(|claim| claim.line)
            .collect();

        assert_eq!(
            lines,
            [
                "1. proven (test tests/koteli_parse.rs::criterion_1_rejects_empty): empty input is an error",
                "2. proven (the system's Criteria check): test: parse::tests::empty",
                "3. reviewed: output is sorted",
                "4. unchecked: nothing else changes",
            ]
        );
    }

    #[test]
    fn a_named_test_proves_nothing_unless_tests_passed_and_a_grounded_unmet_refutes() {
        let criteria = vec![
            "empty input is an error".to_string(),
            "test: parse::tests::empty".to_string(),
        ];
        let changes = [change("tests/koteli_parse.rs", TEST)];
        for status in [ValidationStatus::Skipped, ValidationStatus::Failed] {
            let checks = [
                checked(TESTS_CHECK, status, ""),
                checked(
                    CRITERIA_CHECK,
                    ValidationStatus::Failed,
                    "unmet: `test: parse::tests::empty` (no test is named `parse::tests::empty`)",
                ),
            ];
            let states: Vec<ClaimState> = claims(&criteria, &changes, &checks, &[])
                .into_iter()
                .map(|claim| claim.state)
                .collect();
            assert_eq!(
                states,
                [ClaimState::Unchecked, ClaimState::Refuted],
                "{status:?}"
            );
        }
        let partly = [checked(
            CRITERIA_CHECK,
            ValidationStatus::Skipped,
            "not checked: `file: a.rs` (no checkout); met: `test: parse::tests::empty`",
        )];
        let states: Vec<ClaimState> = claims(&criteria, &[], &partly, &[])
            .into_iter()
            .map(|claim| claim.state)
            .collect();
        assert_eq!(states, [ClaimState::Unchecked, ClaimState::Proven]);
        let checks = [checked(TESTS_CHECK, ValidationStatus::Passed, "")];
        let refuted = claims(
            &criteria[..1],
            &changes,
            &checks,
            &[finding(
                "empty input is an error",
                Verdict::Unmet,
                Some("Ok(())"),
            )],
        );
        assert_eq!(
            refuted[0].line,
            "1. refuted (review quotes src/lib.rs: `Ok(())`): empty input is an error"
        );
        let mut falsified = finding("empty input is an error", Verdict::Unmet, Some("Ok(())"));
        falsified.reason = Some(format!("{FALSIFIER_REASON}it accepts empty input"));
        assert_eq!(
            claims(&criteria[..1], &changes, &checks, &[falsified])[0].line,
            "1. refuted (falsifier quotes src/lib.rs: `Ok(())`): empty input is an error"
        );
    }

    #[test]
    fn claims_are_recorded_read_back_and_merged_strongest_first() {
        let tester = claims(
            &["a".to_string(), "b".to_string()],
            &[change("tests/koteli_a.rs", TEST)],
            &[checked(TESTS_CHECK, ValidationStatus::Passed, "")],
            &[],
        );
        let implementer = claims(
            &["a".to_string(), "b".to_string()],
            &[],
            &[],
            &[
                finding("a", Verdict::Met, None),
                finding("b", Verdict::Met, None),
            ],
        );
        let recorded = check(&tester).expect("claims");
        assert_eq!(recorded.status, ValidationStatus::Passed);
        let read = parse(recorded.message.as_deref().unwrap());
        assert_eq!(read, tester);

        let merged = merge([implementer.clone(), read]);
        let states: Vec<ClaimState> = merged.iter().map(|claim| claim.state).collect();
        assert_eq!(states, [ClaimState::Proven, ClaimState::Reviewed]);
        assert!(check(&[]).is_none());

        let refuted = vec![Claim::new(1, ClaimState::Refuted, None, "a")];
        assert_eq!(merge([tester, refuted])[0].state, ClaimState::Refuted);
    }
}
