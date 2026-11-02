//! The completion gate: a high-risk change the system cannot verify merges
//! only when a human accepts it (ADR-0013, slices AO4 and AO6).
//!
//! The workflow asks the gate between validation and commit. The system
//! decides when to ask ([`needs_approval`]); only an [`Approver`] holding
//! `approve:unverified-merge` may say yes, and no compiled agent authority
//! holds it.

use async_trait::async_trait;
use koteli_shared::task::{RiskLevel, Task};

use crate::authority::{Approval, Grant};
use crate::validation::ValidationResult;
use crate::verification::{Verification, VerificationState};

/// The name of the check a refusal records, beside the validation checks.
pub const GATE_CHECK: &str = "CompletionGate";

/// Whether `task`'s change needs a human's yes before it merges.
///
/// WHY high risk only: a lower-risk change below `VERIFIED` merges with
/// the report saying what was skipped; asking on every non-Rust change
/// would train people to approve without reading.
pub fn needs_approval(task: &Task, verification: &Verification) -> bool {
    task.brief.risk.level == RiskLevel::High && verification.state < VerificationState::Verified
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
    /// they earned.
    async fn decide(
        &self,
        task: &Task,
        verification: &Verification,
        checks: &[ValidationResult],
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
    ) -> GateDecision {
        GateDecision::Refused {
            reason: NO_APPROVER.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                needs_approval(task, &verification),
                expected,
                "{:?} {}",
                task.brief.risk.level,
                verification.state
            );
        }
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
