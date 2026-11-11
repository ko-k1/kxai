//! Disputes over review findings (Roadmap 4.2, first slice; ADR-0013, AO7).
//!
//! When the independent review finds a criterion unmet, the implementer may
//! answer with a dispute: a claim and the line of its change that shows the
//! criterion met. The system, not either agent, decides what a dispute is
//! worth: it counts only against a criterion the last review found unmet,
//! once per criterion, and only when its quote is a line of the change. The
//! reviewer then sees it. When the reviewer still quotes a line that shows
//! the criterion unmet, two grounded claims stand against each other, and
//! the human whose chat delegated the task decides at the completion gate.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard};

use koteli_shared::context::truncate_chars;
use koteli_shared::event::FileChange;
use koteli_shared::id::TaskId;
use serde::{Deserialize, Serialize};

use crate::review::{Finding, Verdict, quotes_change};
use crate::validation::ValidationResult;

/// The name of the check a contested criterion records.
pub const DISPUTE_CHECK: &str = "ReviewDispute";

/// The shortest part of a criterion a dispute may name it by.
const MIN_CRITERION_CHARS: usize = 8;
const QUOTE_CHARS: usize = 200;
const CLAIM_CHARS: usize = 300;

/// The implementer's answer to one unmet finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dispute {
    pub criterion: String,
    /// The changed file the dispute points at.
    pub file: String,
    /// The line of that file it rests on.
    pub quote: String,
    /// Why that line meets the criterion, in one sentence.
    pub claim: String,
}

/// Why a dispute was refused when it was made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DisputeError {
    #[error("the last review of this task found no criterion unmet; there is nothing to dispute")]
    NothingUnmet,
    #[error("the last review did not find {0:?} unmet; name one of: {1}")]
    NotUnmet(String, String),
    #[error("{0:?} was already disputed in this task; change the code to meet it instead")]
    AlreadyDisputed(String),
}

/// One task's place in the dispute rounds, as a worker checkpoint keeps it
/// across a daemon restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDisputeState {
    /// The criteria the last review found unmet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmet: Vec<String>,
    /// Disputes waiting for the next review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<Dispute>,
    /// Criteria a review already saw disputed, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disputed: Vec<String>,
}

impl TaskDisputeState {
    pub fn is_empty(&self) -> bool {
        self.unmet.is_empty() && self.pending.is_empty() && self.disputed.is_empty()
    }
}

/// The disputes waiting for each task's next review, and what each task's
/// last review left open to dispute.
pub struct DisputeLedger {
    capacity: usize,
    state: Mutex<LedgerState>,
}

#[derive(Default)]
struct LedgerState {
    tasks: HashMap<TaskId, TaskDisputes>,
    /// First-seen order, oldest first, for the bound.
    order: VecDeque<TaskId>,
}

#[derive(Default)]
struct TaskDisputes {
    /// The criteria the last review found unmet.
    unmet: Vec<String>,
    pending: Vec<Dispute>,
    /// Criteria a review already saw disputed.
    disputed: HashSet<String>,
}

impl DisputeLedger {
    /// A ledger that remembers at most `capacity` tasks.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            state: Mutex::default(),
        }
    }

    /// Records the criteria `task`'s latest review found unmet: the only
    /// ones its implementer may dispute before the next review.
    pub fn record_unmet(&self, task: TaskId, unmet: Vec<String>) {
        let mut state = self.lock();
        if unmet.is_empty() && !state.tasks.contains_key(&task) {
            return;
        }
        self.entry(&mut state, task).unmet = unmet;
    }

    /// Whether `task`'s last review left a criterion its implementer may
    /// still dispute.
    pub fn has_open(&self, task: TaskId) -> bool {
        self.lock().tasks.get(&task).is_some_and(|disputes| {
            disputes
                .unmet
                .iter()
                .any(|criterion| !disputes.disputed.contains(criterion))
        })
    }

    /// Keeps `dispute` for `task`'s next review and returns the criterion
    /// it names, or why it may not be made. A later dispute of the same
    /// criterion before that review replaces it.
    ///
    /// WHY by text: the implementer sees the criterion only as the failed
    /// review's message quotes it, so a unique part of it is enough.
    pub fn submit(&self, task: TaskId, dispute: Dispute) -> Result<String, DisputeError> {
        let mut state = self.lock();
        let disputes = state
            .tasks
            .get_mut(&task)
            .filter(|disputes| !disputes.unmet.is_empty())
            .ok_or(DisputeError::NothingUnmet)?;
        let criterion = named(&disputes.unmet, &dispute.criterion).ok_or_else(|| {
            DisputeError::NotUnmet(dispute.criterion.clone(), disputes.unmet.join("; "))
        })?;
        if disputes.disputed.contains(&criterion) {
            return Err(DisputeError::AlreadyDisputed(criterion));
        }
        disputes.pending.retain(|kept| kept.criterion != criterion);
        disputes.pending.push(Dispute {
            criterion: criterion.clone(),
            file: dispute.file.trim().to_owned(),
            quote: truncate_chars(dispute.quote.trim(), QUOTE_CHARS),
            claim: truncate_chars(dispute.claim.trim(), CLAIM_CHARS),
        });
        Ok(criterion)
    }

    /// `task`'s state, for its checkpoint; `None` when there is none.
    pub fn snapshot(&self, task: TaskId) -> Option<TaskDisputeState> {
        let state = self.lock();
        let disputes = state.tasks.get(&task)?;
        let mut disputed: Vec<String> = disputes.disputed.iter().cloned().collect();
        disputed.sort();
        let snapshot = TaskDisputeState {
            unmet: disputes.unmet.clone(),
            pending: disputes.pending.clone(),
            disputed,
        };
        (!snapshot.is_empty()).then_some(snapshot)
    }

    /// Puts back the state a checkpoint of `task` kept, replacing what the
    /// ledger held for it.
    pub fn restore(&self, task: TaskId, saved: TaskDisputeState) {
        let mut state = self.lock();
        let disputes = self.entry(&mut state, task);
        disputes.unmet = saved.unmet;
        disputes.pending = saved.pending;
        disputes.disputed = saved.disputed.into_iter().collect();
    }

    /// Removes and returns `task`'s pending disputes; none of the criteria
    /// they name may be disputed again.
    ///
    /// WHY once: a second round would only repeat the same two quotes, and
    /// the `ReviewDispute` check records both when they still disagree.
    pub fn take(&self, task: TaskId) -> Vec<Dispute> {
        let mut state = self.lock();
        let Some(disputes) = state.tasks.get_mut(&task) else {
            return Vec::new();
        };
        let pending = std::mem::take(&mut disputes.pending);
        disputes
            .disputed
            .extend(pending.iter().map(|dispute| dispute.criterion.clone()));
        pending
    }

    fn entry<'a>(&self, state: &'a mut LedgerState, task: TaskId) -> &'a mut TaskDisputes {
        if !state.tasks.contains_key(&task) {
            state.order.push_back(task);
            // WHY bounded: a task that never reaches another review would
            // otherwise stay for the daemon's lifetime.
            while state.order.len() > self.capacity {
                if let Some(oldest) = state.order.pop_front() {
                    state.tasks.remove(&oldest);
                }
            }
        }
        state.tasks.entry(task).or_default()
    }

    fn lock(&self) -> MutexGuard<'_, LedgerState> {
        // WHY recover: the ledger holds plain values, and a panic elsewhere
        // must not stop every later review.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The one criterion of `unmet` that `name` names: equal to it, or a part
/// of only it.
fn named(unmet: &[String], name: &str) -> Option<String> {
    let name = name.trim();
    if let Some(exact) = unmet.iter().find(|criterion| criterion.trim() == name) {
        return Some(exact.clone());
    }
    if name.chars().count() < MIN_CRITERION_CHARS {
        return None;
    }
    let name = name.to_lowercase();
    let mut matching = unmet
        .iter()
        .filter(|criterion| criterion.to_lowercase().contains(&name));
    match (matching.next(), matching.next()) {
        (Some(only), None) => Some(only.clone()),
        _ => None,
    }
}

/// `disputes` that quote a line of `changes`, and a note for each one that
/// does not.
///
/// WHY: a dispute weighs against a finding that quotes the change, so it
/// must quote the change too, not rest on the implementer's word.
pub fn ground(disputes: Vec<Dispute>, changes: &[FileChange]) -> (Vec<Dispute>, Vec<String>) {
    let (grounded, ungrounded): (Vec<_>, Vec<_>) = disputes
        .into_iter()
        .partition(|dispute| quotes_change(&dispute.file, &dispute.quote, changes));
    let notes = ungrounded
        .iter()
        .map(|dispute| {
            format!(
                "the dispute of {:?} was not weighed: {} holds no line `{}` after the change",
                dispute.criterion, dispute.file, dispute.quote
            )
        })
        .collect();
    (grounded, notes)
}

/// A criterion the reviewer and the implementer each answered with a line
/// of the change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contest {
    pub finding: Finding,
    pub dispute: Dispute,
}

/// `findings` with each unmet criterion that a grounded dispute answers
/// taken out of the review's hands, and those contests.
///
/// WHY not the reviewer's word alone: once both sides quote the change,
/// neither model's view is evidence over the other's; sending the change
/// back would only repeat the disagreement until the retries ran out.
pub fn contest(findings: Vec<Finding>, disputes: &[Dispute]) -> (Vec<Finding>, Vec<Contest>) {
    let mut contests = Vec::new();
    let findings = findings
        .into_iter()
        .map(|finding| {
            let dispute = disputes
                .iter()
                .find(|dispute| dispute.criterion == finding.criterion);
            match dispute {
                Some(dispute) if finding.verdict == Verdict::Unmet => {
                    contests.push(Contest {
                        finding: finding.clone(),
                        dispute: dispute.clone(),
                    });
                    Finding {
                        verdict: Verdict::Unclear,
                        reason: Some("contested; see the ReviewDispute check".into()),
                        ..finding
                    }
                }
                _ => finding,
            }
        })
        .collect();
    (findings, contests)
}

/// Who settles a contest the review leaves standing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settler {
    /// The completion gate asks a human (a high-risk change).
    Human,
    /// No human is asked: the report states both sides (an elevated-risk
    /// change, which the completion gate never stops).
    Report,
}

/// The [`DISPUTE_CHECK`] `contests` record: skipped with both sides' lines,
/// so the change is `PARTIAL`; `settler` says who decides, so the record
/// never promises a human the completion gate will not ask.
pub fn check(contests: &[Contest], settler: Settler) -> Option<ValidationResult> {
    if contests.is_empty() {
        return None;
    }
    let lines: Vec<String> = contests
        .iter()
        .map(|Contest { finding, dispute }| {
            let mut line = format!("criterion contested: {} — reviewer", finding.criterion);
            if let (Some(file), Some(quote)) = (&finding.file, &finding.quote) {
                line.push_str(&format!(" {file}: `{}`", quote.trim()));
            }
            if let Some(reason) = &finding.reason {
                line.push_str(&format!(" ({reason})"));
            }
            line.push_str(&format!(
                "; implementer {}: `{}` ({})",
                dispute.file, dispute.quote, dispute.claim
            ));
            line
        })
        .collect();
    Some(ValidationResult::skipped(
        DISPUTE_CHECK,
        false,
        format!(
            "{}; {}",
            lines.join("; "),
            match settler {
                Settler::Human => "a human decides",
                Settler::Report => "no human is asked; read both sides before relying on it",
            }
        ),
    ))
}

#[cfg(test)]
mod tests {
    use koteli_shared::event::ChangeType;

    use super::*;
    use crate::validation::ValidationStatus;
    use crate::verification::{VerificationState, assess};

    const TTL: &str = "a session older than an hour is rejected";
    const COOKIE: &str = "the cookie name is unchanged";

    fn dispute(criterion: &str, quote: &str) -> Dispute {
        Dispute {
            criterion: criterion.into(),
            file: "src/auth/session.rs".into(),
            quote: quote.into(),
            claim: "3600 seconds is an hour".into(),
        }
    }

    fn change() -> FileChange {
        FileChange {
            path: "src/auth/session.rs".into(),
            old_hash: None,
            new_content: b"pub const TTL: u64 = 3600;\nconst COOKIE: &str = \"sid\";\n".to_vec(),
            change_type: ChangeType::Create,
        }
    }

    fn unmet(criterion: &str) -> Finding {
        Finding {
            criterion: criterion.into(),
            verdict: Verdict::Unmet,
            file: Some("src/auth/session.rs".into()),
            quote: Some("TTL: u64 = 3600".into()),
            reason: Some("an hour is not rejected".into()),
        }
    }

    #[test]
    fn only_a_criterion_the_last_review_found_unmet_may_be_disputed_once() {
        let ledger = DisputeLedger::new(8);
        let task = TaskId::new();
        assert_eq!(
            ledger.submit(task, dispute(TTL, "TTL")),
            Err(DisputeError::NothingUnmet)
        );

        assert!(!ledger.has_open(task));
        ledger.record_unmet(task, vec![TTL.into(), COOKIE.into()]);
        assert!(ledger.has_open(task));
        assert!(matches!(
            ledger.submit(task, dispute("the error message is kept", "TTL")),
            Err(DisputeError::NotUnmet(..))
        ));
        assert!(
            matches!(
                ledger.submit(task, dispute("the", "TTL")),
                Err(DisputeError::NotUnmet(..))
            ),
            "a short part names nothing"
        );
        assert_eq!(
            ledger.submit(task, dispute("Older Than An Hour", "TTL")),
            Ok(TTL.to_owned()),
            "a unique part names the criterion"
        );
        assert_eq!(
            ledger.submit(task, dispute(TTL, "TTL: u64 = 3600")),
            Ok(TTL.to_owned())
        );

        let taken = ledger.take(task);
        assert_eq!(taken.len(), 1, "the later dispute replaced the earlier");
        assert_eq!(taken[0].quote, "TTL: u64 = 3600");
        assert!(ledger.take(task).is_empty());
        assert_eq!(
            ledger.submit(task, dispute(TTL, "TTL")),
            Err(DisputeError::AlreadyDisputed(TTL.to_owned()))
        );

        ledger.record_unmet(task, vec![TTL.into()]);
        assert!(!ledger.has_open(task), "a disputed criterion is closed");
        ledger.record_unmet(task, Vec::new());
        assert_eq!(
            ledger.submit(task, dispute(COOKIE, "COOKIE")),
            Err(DisputeError::NothingUnmet),
            "a passing review closes the disputes"
        );
    }

    #[test]
    fn a_restored_snapshot_keeps_what_may_still_be_disputed() {
        let before = DisputeLedger::new(8);
        let task = TaskId::new();
        assert_eq!(before.snapshot(task), None);
        before.record_unmet(task, vec![TTL.into(), COOKIE.into()]);
        before.submit(task, dispute(TTL, "TTL")).unwrap();
        before.take(task);
        before.submit(task, dispute(COOKIE, "COOKIE")).unwrap();
        let saved = before.snapshot(task).unwrap();
        assert_eq!(saved.disputed, [TTL]);
        assert_eq!(saved.pending.len(), 1);

        // A daemon restart: a new ledger, the checkpoint's state put back.
        let after = DisputeLedger::new(8);
        after.restore(task, saved.clone());
        assert_eq!(after.snapshot(task), Some(saved));
        assert!(after.has_open(task), "COOKIE is still open");
        assert_eq!(
            after.submit(task, dispute(TTL, "TTL")),
            Err(DisputeError::AlreadyDisputed(TTL.to_owned())),
            "a criterion a review saw disputed stays closed"
        );
        assert_eq!(after.take(task)[0].criterion, COOKIE);

        after.record_unmet(task, Vec::new());
        after.take(task);
        let closed = after.snapshot(task).unwrap();
        assert!(closed.unmet.is_empty() && closed.pending.is_empty());
    }

    #[test]
    fn past_its_bound_the_ledger_forgets_the_oldest_task() {
        let ledger = DisputeLedger::new(2);
        let tasks = [TaskId::new(), TaskId::new(), TaskId::new()];
        for task in tasks {
            ledger.record_unmet(task, vec![TTL.into()]);
        }

        assert_eq!(
            ledger.submit(tasks[0], dispute(TTL, "TTL")),
            Err(DisputeError::NothingUnmet)
        );
        assert!(ledger.submit(tasks[2], dispute(TTL, "TTL")).is_ok());
    }

    #[test]
    fn a_dispute_is_weighed_only_on_a_line_of_the_change() {
        let (grounded, notes) = ground(
            vec![
                dispute(TTL, "TTL: u64 = 3600"),
                dispute(COOKIE, "COOKIE: &str = \"session\""),
            ],
            &[change()],
        );

        assert_eq!(grounded, [dispute(TTL, "TTL: u64 = 3600")]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("not weighed"), "{notes:?}");
    }

    #[test]
    fn a_grounded_dispute_turns_a_standing_unmet_into_a_contest_for_a_human() {
        let disputes = [dispute(TTL, "TTL: u64 = 3600")];
        let met = Finding {
            verdict: Verdict::Met,
            ..unmet(TTL)
        };

        let (findings, contests) = contest(vec![met.clone(), unmet(COOKIE)], &disputes);
        assert!(contests.is_empty(), "a conceded criterion is settled");
        assert_eq!(findings, [met, unmet(COOKIE)], "an undisputed unmet stands");

        let (findings, contests) = contest(vec![unmet(TTL)], &disputes);
        assert_eq!(findings[0].verdict, Verdict::Unclear);
        assert_eq!(contests.len(), 1);
        let check = check(&contests, Settler::Human).unwrap();
        assert_eq!(check.check_name, DISPUTE_CHECK);
        assert_eq!(check.status, ValidationStatus::Skipped);
        assert_eq!(
            check.message.as_deref(),
            Some(
                "criterion contested: a session older than an hour is rejected — reviewer \
                 src/auth/session.rs: `TTL: u64 = 3600` (an hour is not rejected); implementer \
                 src/auth/session.rs: `TTL: u64 = 3600` (3600 seconds is an hour); a human decides"
            )
        );
        assert_eq!(
            assess(&[ValidationResult::passed("Tests", false), check]).state,
            VerificationState::Partial,
            "a contest leaves the change short of VERIFIED, so the gate asks"
        );
        assert!(super::check(&[], Settler::Human).is_none());
    }
}
