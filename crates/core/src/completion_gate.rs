//! The completion gate: a high-risk change, or one whose task scores at
//! least [`HUMAN_REVIEW_SCORE`], that the system cannot verify merges only
//! when a human accepts it (ADR-0013, slices AO4 and AO6; the model
//! router's "above 0.80, Powerful plus human review").
//!
//! The workflow asks the gate between validation and commit. The system
//! decides when to ask ([`needs_approval`]); only an [`Approver`] holding
//! `approve:unverified-merge` may say yes, and no compiled agent authority
//! holds it.

use async_trait::async_trait;
use koteli_shared::id::TaskId;
use koteli_shared::task::{RiskLevel, Task};

use crate::authority::{Approval, Grant};
use crate::task_complexity::Complexity;
use crate::validation::ValidationResult;
use crate::verification::{Verification, VerificationState};

/// The name of the check a refusal records, beside the validation checks.
pub const GATE_CHECK: &str = "CompletionGate";

/// The complexity score, in thousandths, from which an unverified change
/// needs a human's yes: the model router's "above 0.80, Powerful plus human
/// review".
pub const HUMAN_REVIEW_SCORE: u16 = 800;

/// Why a change needs a human's yes; at least one part holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalNeed {
    /// The task's risk is high.
    pub high_risk: bool,
    /// The task's score, when it is at least [`HUMAN_REVIEW_SCORE`].
    pub complexity: Option<Complexity>,
}

impl ApprovalNeed {
    /// What the change is, for the gate's check message: `high-risk
    /// change`, `change scoring 0.85 (powerful)`, or both.
    pub fn subject(&self) -> String {
        match (&self.complexity, self.high_risk) {
            (None, _) => "high-risk change".into(),
            (Some(complexity), high_risk) => format!(
                "{}change scoring {} ({})",
                if high_risk { "high-risk " } else { "" },
                complexity.score(),
                complexity.tier.as_str()
            ),
        }
    }
}

/// Where the gate finds the score of a task's current plan.
pub trait TaskScores: Send + Sync {
    /// The score of `task`'s latest plan, if it has one.
    fn complexity(&self, task: TaskId) -> Option<Complexity>;
}

/// Why `task`'s change needs a human's yes before it merges, or `None`
/// when it may merge without one. `complexity` is the score of the task's
/// current plan.
///
/// WHY high risk or a high score only: a lower change below `VERIFIED`
/// merges with the report saying what was skipped; asking on every
/// non-Rust change would train people to approve without reading. A score
/// of 0.80 takes most factors at once, so it asks rarely.
pub fn needs_approval(
    task: &Task,
    verification: &Verification,
    complexity: Option<&Complexity>,
) -> Option<ApprovalNeed> {
    if verification.state >= VerificationState::Verified {
        return None;
    }
    let need = ApprovalNeed {
        high_risk: task.brief.risk.level == RiskLevel::High,
        complexity: complexity
            .filter(|complexity| complexity.thousandths >= HUMAN_REVIEW_SCORE)
            .cloned(),
    };
    (need.high_risk || need.complexity.is_some()).then_some(need)
}

/// Who may accept a change, and the grants that let them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approver {
    /// Who answers, for the report and the log.
    pub name: String,
    pub grants: Vec<Grant>,
}

impl Approver {
    /// A human answering through a client, who holds the merge approval.
    pub fn human(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            grants: vec![Grant::Approve(Approval::UnverifiedMerge)],
        }
    }

    /// Whether this approver may accept an unverified merge.
    pub fn may_approve_merge(&self) -> bool {
        self.grants
            .contains(&Grant::Approve(Approval::UnverifiedMerge))
    }
}

/// What the gate decided about one change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    Approved { by: String },
    Refused { reason: String },
}

/// Decides whether a change [`needs_approval`] marked may merge.
#[async_trait]
pub trait CompletionGate: Send + Sync {
    /// `checks` are the change's validation results, `verification` what
    /// they earned, and `need` why the gate is asked.
    async fn decide(
        &self,
        task: &Task,
        verification: &Verification,
        checks: &[ValidationResult],
        need: &ApprovalNeed,
    ) -> GateDecision;
}

/// The gate when no human can be asked: it refuses every change.
pub struct RefuseAll;

/// Why [`RefuseAll`] and a gate with no approver for the task refuse.
pub const NO_APPROVER: &str =
    "no human can approve this change; delegate it from a chat to be asked";

#[async_trait]
impl CompletionGate for RefuseAll {
    async fn decide(
        &self,
        _task: &Task,
        _verification: &Verification,
        _checks: &[ValidationResult],
        _need: &ApprovalNeed,
    ) -> GateDecision {
        GateDecision::Refused {
            reason: NO_APPROVER.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_complexity::ModelTier;
    use crate::task_policy::tests::task;
    use crate::task_risk;
    use crate::validation::{ValidationResult, ValidationStatus};
    use crate::verification::assess;

    fn assessed(targets: &[&str]) -> Task {
        let mut task = task(targets);
        task.brief.risk = task_risk::assess(&task);
        task
    }

    fn checked(status: ValidationStatus) -> Verification {
        assess(&[ValidationResult {
            check_name: "Tests".into(),
            status,
            is_hard: true,
            message: None,
            run: None,
        }])
    }

    #[test]
    fn only_a_high_risk_change_below_verified_needs_approval() {
        let high = assessed(&["src/auth/session.rs"]);
        let low = assessed(&["src/util.rs"]);
        assert_eq!(high.brief.risk.level, RiskLevel::High);

        for (task, verification, expected) in [
            (&high, checked(ValidationStatus::Skipped), true),
            (&high, assess(&[]), true),
            (&high, checked(ValidationStatus::Failed), true),
            (&high, checked(ValidationStatus::Passed), false),
            (&low, checked(ValidationStatus::Skipped), false),
            (&low, assess(&[]), false),
        ] {
            assert_eq!(
                needs_approval(task, &verification, None).is_some(),
                expected,
                "{:?} {}",
                task.brief.risk.level,
                verification.state
            );
        }
    }

    fn scored(thousandths: u16) -> Complexity {
        Complexity {
            thousandths,
            tier: ModelTier::for_score(thousandths),
            factors: Vec::new(),
        }
    }

    #[test]
    fn a_change_scoring_0_80_or_more_below_verified_needs_approval() {
        let low = assessed(&["src/util.rs"]);
        assert_eq!(low.brief.risk.level, RiskLevel::Low);

        for (score, verification, expected) in [
            (800, checked(ValidationStatus::Skipped), true),
            (950, assess(&[]), true),
            (800, checked(ValidationStatus::Failed), true),
            (800, checked(ValidationStatus::Passed), false),
            (799, checked(ValidationStatus::Skipped), false),
        ] {
            let need = needs_approval(&low, &verification, Some(&scored(score)));
            assert_eq!(need.is_some(), expected, "{score} {}", verification.state);
            if let Some(need) = need {
                assert!(!need.high_risk);
                assert_eq!(need.complexity, Some(scored(score)));
            }
        }
    }

    #[test]
    fn the_need_names_the_risk_and_the_score_that_asked() {
        let skipped = checked(ValidationStatus::Skipped);
        let high = assessed(&["src/auth/session.rs"]);
        let low = assessed(&["src/util.rs"]);

        let subject = |task: &Task, score| {
            needs_approval(task, &skipped, Some(&scored(score))).map(|need| need.subject())
        };
        assert_eq!(subject(&high, 100).as_deref(), Some("high-risk change"));
        assert_eq!(
            subject(&low, 850).as_deref(),
            Some("change scoring 0.85 (powerful)")
        );
        assert_eq!(
            subject(&high, 850).as_deref(),
            Some("high-risk change scoring 0.85 (powerful)")
        );
        assert_eq!(subject(&low, 799), None);
    }

    #[test]
    fn a_human_may_approve_and_an_empty_approver_may_not() {
        assert!(Approver::human("human").may_approve_merge());
        let agent = Approver {
            name: "agent".into(),
            grants: vec![Grant::Execute],
        };
        assert!(!agent.may_approve_merge());
    }

    #[tokio::test]
    async fn with_no_approver_the_gate_refuses() {
        let decision = RefuseAll
            .decide(
                &assessed(&["src/auth/session.rs"]),
                &checked(ValidationStatus::Skipped),
                &[],
                &ApprovalNeed {
                    high_risk: true,
                    complexity: None,
                },
            )
            .await;
        assert_eq!(
            decision,
            GateDecision::Refused {
                reason: NO_APPROVER.into()
            }
        );
    }
}
