//! Independent review of a high-risk change against its acceptance criteria
//! (ADR-0013, slice AO7).
//!
//! A reviewer model reports each criterion as met, unmet, or unclear. The
//! system keeps only what it can check: an `unmet` must quote a line that is
//! in a changed file, or it counts as unclear. A review is a decision about
//! the change, never evidence for it, so it cannot make a change
//! `VERIFIED` (see [`crate::verification::assess`]).

use koteli_shared::event::FileChange;
use koteli_shared::task::{RiskAssessment, RiskFactor};
use serde::Deserialize;

use crate::validation::ValidationResult;

/// The name of the check a review records, beside the validation checks.
pub const REVIEW_CHECK: &str = "Review";

/// The shortest quote that can ground a finding; anything shorter matches
/// almost every file.
const MIN_QUOTE_CHARS: usize = 3;

/// What the reviewer said about one criterion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Met,
    Unmet,
    Unclear,
}

/// The review of one acceptance criterion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub criterion: String,
    pub verdict: Verdict,
    /// The changed file the finding points at.
    pub file: Option<String>,
    /// The line of that file it rests on.
    pub quote: Option<String>,
    pub reason: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    findings: Vec<RawFinding>,
}

#[derive(Deserialize)]
struct RawFinding {
    /// 1-based, in the order the criteria were given.
    index: usize,
    verdict: Verdict,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    quote: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// One finding per criterion from the reviewer's `answer`; a criterion it
/// left out is unclear.
///
/// WHY tolerate prose around the object: models wrap JSON in sentences or
/// fences, and the object alone is what is checked.
pub fn parse(answer: &str, criteria: &[String]) -> Result<Vec<Finding>, String> {
    let (Some(start), Some(end)) = (answer.find('{'), answer.rfind('}')) else {
        return Err("no JSON object in the answer".into());
    };
    let answer: Answer = serde_json::from_str(&answer[start..=end.max(start)])
        .map_err(|error| format!("malformed answer: {error}"))?;
    Ok(criteria
        .iter()
        .enumerate()
        .map(
            |(index, criterion)| match answer.findings.iter().find(|raw| raw.index == index + 1) {
                Some(raw) => Finding {
                    criterion: criterion.clone(),
                    verdict: raw.verdict,
                    file: raw.file.clone(),
                    quote: raw.quote.clone(),
                    reason: raw.reason.clone(),
                },
                None => Finding {
                    criterion: criterion.clone(),
                    verdict: Verdict::Unclear,
                    file: None,
                    quote: None,
                    reason: Some("the reviewer did not answer it".into()),
                },
            },
        )
        .collect())
}

/// `findings` with every `unmet` that quotes no line of the changed file it
/// names downgraded to unclear.
///
/// WHY: an `unmet` sends the change back to its implementer, so it must rest
/// on the change itself, not on the reviewer's word.
pub fn ground(findings: Vec<Finding>, changes: &[FileChange]) -> Vec<Finding> {
    findings
        .into_iter()
        .map(|finding| {
            if finding.verdict != Verdict::Unmet || is_grounded(&finding, changes) {
                return finding;
            }
            Finding {
                verdict: Verdict::Unclear,
                reason: Some(format!(
                    "{} (not grounded: no quoted line of a changed file)",
                    finding.reason.as_deref().unwrap_or("unmet")
                )),
                ..finding
            }
        })
        .collect()
}

fn is_grounded(finding: &Finding, changes: &[FileChange]) -> bool {
    let (Some(file), Some(quote)) = (&finding.file, &finding.quote) else {
        return false;
    };
    quotes_change(file, quote, changes)
}

/// Whether `quote` is part of a line `file` holds after `changes`.
pub(crate) fn quotes_change(file: &str, quote: &str, changes: &[FileChange]) -> bool {
    let quote = quote.trim();
    if quote.chars().count() < MIN_QUOTE_CHARS {
        return false;
    }
    changes
        .iter()
        .filter(|change| change.path == file)
        .any(|change| {
            String::from_utf8_lossy(&change.new_content)
                .lines()
                .any(|line| line.trim().contains(quote))
        })
}

/// The `Review` check `findings` earn: failed (soft) on a grounded unmet
/// criterion, passed otherwise, counting met and unclear ones.
pub fn check(findings: &[Finding]) -> ValidationResult {
    let unmet: Vec<String> = findings
        .iter()
        .filter(|finding| finding.verdict == Verdict::Unmet)
        .map(|finding| {
            let mut line = format!("criterion not met: {}", finding.criterion);
            if let (Some(file), Some(quote)) = (&finding.file, &finding.quote) {
                line.push_str(&format!(" — {file}: `{}`", quote.trim()));
            }
            if let Some(reason) = &finding.reason {
                line.push_str(&format!(" ({reason})"));
            }
            line
        })
        .collect();
    if !unmet.is_empty() {
        // WHY soft: the implementer can fix it; a retry gets this message.
        return ValidationResult::failed(REVIEW_CHECK, false, unmet.join("; "));
    }
    let met = findings
        .iter()
        .filter(|finding| finding.verdict == Verdict::Met)
        .count();
    let unclear = findings.len() - met;
    let mut message = format!("{met} of {} criteria met", findings.len());
    if unclear > 0 {
        message.push_str(&format!(", {unclear} unclear"));
    }
    ValidationResult {
        message: Some(message),
        ..ValidationResult::passed(REVIEW_CHECK, false)
    }
}

/// The `Review` check when no review could be made, saying why.
pub fn skipped(reason: impl Into<String>) -> ValidationResult {
    ValidationResult::skipped(REVIEW_CHECK, false, reason)
}

const SECURITY_CHECKS: &[&str] = &[
    "[security] No secret, password, token, or private key is written into source, logs, or \
     error messages.",
    "[security] Authentication and authorization checks are not removed or weakened.",
];

const PERSISTED_FORMAT_CHECKS: &[&str] = &[
    "[persisted format] Data written before the change can still be read after it; a migration \
     adds or transforms, never silently drops.",
];

/// The checks a specialist would add for what made `risk` high: security
/// checks for a security-sensitive target, data compatibility for a
/// persisted format; each kind once however many targets raised it.
///
/// WHY system-written: the delegator's criteria say what the change must
/// do; these say what a change of this kind must not break, and they are
/// reviewed even when nobody asked (ADR-0013, AO7).
pub fn specialist_checks(risk: &RiskAssessment) -> Vec<String> {
    let has = |kind: fn(&RiskFactor) -> bool| risk.factors.iter().any(kind);
    let mut checks = Vec::new();
    if has(|factor| matches!(factor, RiskFactor::SecuritySensitive(_))) {
        checks.extend(SECURITY_CHECKS.iter().map(|check| (*check).to_owned()));
    }
    if has(|factor| matches!(factor, RiskFactor::PersistedFormat(_))) {
        checks.extend(
            PERSISTED_FORMAT_CHECKS
                .iter()
                .map(|check| (*check).to_owned()),
        );
    }
    checks
}

#[cfg(test)]
mod tests {
    use koteli_shared::event::ChangeType;

    use super::*;
    use crate::validation::ValidationStatus;

    #[test]
    fn each_high_risk_factor_kind_adds_its_checks_once() {
        let checks = |factors: Vec<RiskFactor>| {
            specialist_checks(&RiskAssessment::from_factors(factors))
                .iter()
                .map(|check| check.split(']').next().unwrap_or_default().to_owned() + "]")
                .collect::<Vec<_>>()
        };
        let security = || RiskFactor::SecuritySensitive("src/auth/session.rs".into());
        let persisted = || RiskFactor::PersistedFormat("db/migrations/001.sql".into());

        assert_eq!(checks(vec![security()]), ["[security]", "[security]"]);
        assert_eq!(checks(vec![persisted()]), ["[persisted format]"]);
        assert_eq!(
            checks(vec![security(), persisted(), security()]),
            ["[security]", "[security]", "[persisted format]"],
            "several targets of one kind add its checks once"
        );
        assert!(
            checks(vec![
                RiskFactor::BuildOrRelease("Cargo.toml".into()),
                RiskFactor::BroadScope("src/".into()),
            ])
            .is_empty(),
            "elevated factors are not reviewed"
        );
    }

    fn criteria() -> Vec<String> {
        vec![
            "a session older than an hour is rejected".into(),
            "the cookie name is unchanged".into(),
        ]
    }

    fn change(path: &str, content: &str) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: None,
            new_content: content.as_bytes().to_vec(),
            change_type: ChangeType::Create,
        }
    }

    #[test]
    fn an_answer_gives_one_finding_per_criterion() {
        let answer = "Here is my review:\n```json\n{\"findings\": [\
            {\"index\": 2, \"verdict\": \"unmet\", \"file\": \"src/auth/session.rs\", \
             \"quote\": \"const COOKIE: &str = \\\"sid2\\\";\", \"reason\": \"renamed\"}]}\n```";

        let findings = parse(answer, &criteria()).unwrap();

        assert_eq!(findings.len(), 2);
        assert_eq!(
            findings[0].verdict,
            Verdict::Unclear,
            "left out means unclear"
        );
        assert_eq!(findings[1].verdict, Verdict::Unmet);
        assert_eq!(findings[1].criterion, "the cookie name is unchanged");
        assert!(parse("no json here", &criteria()).is_err());
        assert!(parse("{\"findings\": 3}", &criteria()).is_err());
    }

    #[test]
    fn an_unmet_finding_stands_only_on_a_quoted_line_of_a_changed_file() {
        let changes = [change(
            "src/auth/session.rs",
            "pub const TTL: u64 = 7200;\nconst COOKIE: &str = \"sid\";\n",
        )];
        let unmet = |file: &str, quote: &str| Finding {
            criterion: "c".into(),
            verdict: Verdict::Unmet,
            file: Some(file.into()),
            quote: Some(quote.into()),
            reason: None,
        };

        let grounded = ground(
            vec![
                unmet("src/auth/session.rs", "  TTL: u64 = 7200 "),
                unmet("src/auth/session.rs", "TTL: u64 = 3600"),
                unmet("src/other.rs", "TTL: u64 = 7200"),
                unmet("src/auth/session.rs", "="),
            ],
            &changes,
        );

        let verdicts: Vec<_> = grounded.iter().map(|finding| finding.verdict).collect();
        assert_eq!(
            verdicts,
            [
                Verdict::Unmet,
                Verdict::Unclear,
                Verdict::Unclear,
                Verdict::Unclear
            ]
        );
        assert!(
            grounded[1]
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("not grounded")),
            "{:?}",
            grounded[1]
        );
    }

    #[test]
    fn the_check_fails_softly_on_an_unmet_criterion_and_otherwise_counts() {
        let finding = |verdict| Finding {
            criterion: "the cookie name is unchanged".into(),
            verdict,
            file: Some("src/auth/session.rs".into()),
            quote: Some("const COOKIE".into()),
            reason: Some("renamed".into()),
        };

        let failed = check(&[finding(Verdict::Met), finding(Verdict::Unmet)]);
        assert_eq!(failed.status, ValidationStatus::Failed);
        assert!(!failed.is_hard, "the implementer may fix it");
        assert_eq!(
            failed.message.as_deref(),
            Some(
                "criterion not met: the cookie name is unchanged — src/auth/session.rs: \
                 `const COOKIE` (renamed)"
            )
        );

        let passed = check(&[finding(Verdict::Met), finding(Verdict::Unclear)]);
        assert_eq!(passed.status, ValidationStatus::Passed);
        assert_eq!(
            passed.message.as_deref(),
            Some("1 of 2 criteria met, 1 unclear")
        );
        assert_eq!(
            check(&[finding(Verdict::Met)]).message.as_deref(),
            Some("1 of 1 criteria met")
        );
        assert_eq!(skipped("timed out").status, ValidationStatus::Skipped);
    }
}
