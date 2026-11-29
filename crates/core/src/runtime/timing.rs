//! Where each task's time goes, attempt by attempt.
//!
//! The runtime records this while it runs a task and decides nothing from
//! it: it is the baseline later changes are measured against.

use std::time::Duration;

use koteli_shared::error::{SystemError, TaskError};
use koteli_shared::event::{ChatStaleRead, StaleRead};

use crate::agent::ChangeCheckUse;
use crate::human_question::AskedQuestion;
use crate::usage::AttemptUsage;
use crate::validation::ValidationResult;

/// One task's queue wait and attempts.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TaskTiming {
    /// From the task's creation to its first dispatch.
    pub queued: Option<Duration>,
    /// One per dispatch, in order.
    pub attempts: Vec<AttemptTiming>,
}

/// One dispatch of a task: its agent's run, then its workflow.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttemptTiming {
    /// The agent's run, from dispatch to its outcome, human waits included.
    pub agent: Option<Duration>,
    /// The part of the agent's run spent waiting for a human, which is not
    /// charged to the task's deadline.
    pub human_wait: Duration,
    /// Validation, the completion gate, and the commit.
    pub workflow: Option<Duration>,
    /// The checks the workflow ran, each with how it ran.
    pub checks: Vec<ValidationResult>,
    /// How the attempt ended, or `Running` while it has not.
    pub outcome: AttemptOutcome,
    /// How the agent used `check_change`; `None` when it was not offered
    /// the tool or did not finish.
    pub change_checks: Option<ChangeCheckUse>,
    /// What the attempt spent on models; `None` before its agent ended, and
    /// in records older than usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AttemptUsage>,
    /// Files the attempt read that other tasks' commits then changed, one
    /// entry per commit, in order; empty in records older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale: Vec<StaleRead>,
    /// Files the attempt read that chat turns' commits then changed, one
    /// entry per commit, in order; empty in records older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chat_stale: Vec<ChatStaleRead>,
    /// What the attempt's worker asked its delegating human, in order;
    /// empty in records older than it.
    ///
    /// WHY optional within record version 1 (approved 2026-11-19, I-041
    /// S1): an older daemon ignores it and a newer one reads its absence
    /// as no question.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<AskedQuestion>,
    /// The world version current when the attempt started (I-056 S3);
    /// `None` without a world and in records older than it.
    ///
    /// WHY optional within record version 1 (accepted 2026-11-27, I-056 S1):
    /// an older daemon ignores it and a newer one reads its absence as
    /// unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_version: Option<u64>,
    /// What the attempt's worker assumed about definitions it relied on and
    /// did not change, in the order first stated (I-077 S2); empty in
    /// records older than it.
    ///
    /// WHY optional within record version 1 (accepted 2026-11-29, I-077
    /// S1): an older daemon ignores it and a newer one reads its absence as
    /// no assumption.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumptions: Vec<crate::assumption::Assumption>,
    /// How a human changed the attempt's course while it ran (I-079 S3),
    /// in order; empty in records older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steers: Vec<SteerRecord>,
}

/// The most steers an attempt keeps.
pub const MAX_STEERS: usize = 20;
/// The longest steer text kept, in characters.
pub const MAX_STEER_CHARS: usize = 200;

/// One steer that changed an attempt's course (I-079 decision 3).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SteerRecord {
    /// `interrupt`, `take_control`, `ask`, or `deny`.
    pub action: String,
    /// What the human said: an ask's words, a denial's reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

impl SteerRecord {
    /// How a causal answer names it: `paused by a human`, `asked: "…"`.
    pub fn label(&self, attempt: usize) -> String {
        let what = match (self.action.as_str(), &self.text) {
            ("interrupt", _) => "paused by a human".to_owned(),
            ("take_control", _) => "a human took control".to_owned(),
            ("ask", Some(text)) => format!("a human asked: {text:?}"),
            ("deny", Some(reason)) => format!("a human denied a tool call: {reason:?}"),
            ("deny", None) => "a human denied a tool call".to_owned(),
            (action, _) => format!("a human steered it ({action})"),
        };
        format!("attempt {attempt}: {what}")
    }
}

/// How an attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttemptOutcome {
    /// The agent or the workflow is still at work.
    Running,
    /// The change was validated and committed.
    Committed,
    /// Validation failed softly and the task runs again.
    Retried,
    /// The task failed on this attempt.
    Failed(FailureKind),
    /// The task was cancelled during this attempt.
    Cancelled,
}

/// What ended a failed attempt, read from the error's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FailureKind {
    /// Validation failed: a hard check, or soft checks after the last retry.
    Checks,
    /// The task's time ran out.
    Deadline,
    /// The task's token budget ran out.
    Budget,
    /// The agent or its model failed, or the agent broke its permissions.
    Agent,
    /// The repository refused the commit.
    Commit,
    /// The daemon stopped while the attempt ran.
    Interrupted,
    /// The model provider was unavailable for now (rate limited,
    /// overloaded, unreachable), after the client's own retries.
    Provider,
    /// Anything else, including broken runtime invariants.
    Internal,
}

impl FailureKind {
    /// The kind of `error`, from its variant, never its text.
    pub fn of(error: &SystemError) -> Self {
        match error {
            SystemError::Task(
                TaskError::ValidationFailed { .. } | TaskError::RetryExhausted { .. },
            ) => Self::Checks,
            SystemError::Task(TaskError::Timeout(_)) | SystemError::Timeout { .. } => {
                Self::Deadline
            }
            SystemError::Task(TaskError::BudgetExceeded { .. }) => Self::Budget,
            SystemError::LLM(error) if error.is_provider_unavailable() => Self::Provider,
            SystemError::Agent(_) | SystemError::LLM(_) | SystemError::Capability(_) => Self::Agent,
            SystemError::Repository(_) => Self::Commit,
            SystemError::Task(TaskError::Interrupted) => Self::Interrupted,
            _ => Self::Internal,
        }
    }
}

impl TaskTiming {
    /// The timing of a task a restart found unfinished: one attempt the
    /// daemon's stop ended, when the task had been dispatched. How long it
    /// ran is unknown.
    pub(super) fn interrupted(dispatched: bool) -> Self {
        Self {
            queued: None,
            attempts: dispatched
                .then(|| AttemptTiming {
                    agent: None,
                    human_wait: Duration::ZERO,
                    workflow: None,
                    checks: Vec::new(),
                    outcome: AttemptOutcome::Failed(FailureKind::Interrupted),
                    change_checks: None,
                    usage: None,
                    stale: Vec::new(),
                    questions: Vec::new(),
                    chat_stale: Vec::new(),
                    world_version: None,
                    assumptions: Vec::new(),
                    steers: Vec::new(),
                })
                .into_iter()
                .collect(),
        }
    }

    /// This timing as a daemon's stop left it: the attempt still running
    /// then ended interrupted. How long it ran is unknown.
    pub(super) fn interrupted_at_stop(mut self) -> Self {
        if let Some(attempt) = self
            .attempts
            .last_mut()
            .filter(|attempt| attempt.outcome == AttemptOutcome::Running)
        {
            attempt.outcome = AttemptOutcome::Failed(FailureKind::Interrupted);
        }
        self
    }

    /// Start an attempt; the first one also records how long the task
    /// waited to be dispatched.
    pub(super) fn begin_attempt(&mut self, queued: Duration, world_version: Option<u64>) {
        if self.attempts.is_empty() {
            self.queued = Some(queued);
        }
        self.attempts.push(AttemptTiming {
            agent: None,
            human_wait: Duration::ZERO,
            workflow: None,
            checks: Vec::new(),
            outcome: AttemptOutcome::Running,
            change_checks: None,
            usage: None,
            stale: Vec::new(),
            questions: Vec::new(),
            chat_stale: Vec::new(),
            world_version,
            assumptions: Vec::new(),
            steers: Vec::new(),
        });
    }

    /// The attempt still running, if any.
    pub(super) fn running(&mut self) -> Option<&mut AttemptTiming> {
        self.attempts
            .last_mut()
            .filter(|attempt| attempt.outcome == AttemptOutcome::Running)
    }

    /// End the running attempt with `outcome`.
    ///
    /// INVARIANT: an ended attempt keeps its outcome, so a late agent
    /// outcome cannot turn a cancelled attempt into a failed one.
    pub(super) fn end(&mut self, outcome: AttemptOutcome) {
        if let Some(attempt) = self.running() {
            attempt.outcome = outcome;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_shared::error::{AgentError, RepoError};
    use std::path::PathBuf;

    #[test]
    fn an_attempt_keeps_its_questions_and_one_without_writes_no_field() {
        let mut attempt = TaskTiming::interrupted(true).attempts.remove(0);
        let bare = serde_json::to_value(&attempt).unwrap();
        assert!(bare.get("questions").is_none(), "{bare}");
        // WHY: an attempt stored before the field must still read.
        let older: AttemptTiming = serde_json::from_value(bare).unwrap();
        assert!(older.questions.is_empty());

        attempt.questions.push(AskedQuestion::new(
            "seconds or milliseconds?".into(),
            &crate::human_question::HumanReply::Answered("seconds".into()),
            Duration::from_millis(1_500),
        ));
        let encoded = serde_json::to_value(&attempt).unwrap();
        assert_eq!(encoded["questions"][0]["reply"], "answered");
        assert_eq!(encoded["questions"][0]["answer"], "seconds");
        let decoded: AttemptTiming = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, attempt);
    }

    #[test]
    fn the_first_attempt_records_the_queue_wait_and_later_ones_keep_it() {
        let mut timing = TaskTiming::default();
        timing.begin_attempt(Duration::from_millis(40), Some(3));
        timing.end(AttemptOutcome::Retried);
        timing.begin_attempt(Duration::from_millis(900), None);

        assert_eq!(timing.queued, Some(Duration::from_millis(40)));
        assert_eq!(timing.attempts.len(), 2);
        assert_eq!(timing.attempts[0].outcome, AttemptOutcome::Retried);
        assert_eq!(timing.attempts[1].outcome, AttemptOutcome::Running);
    }

    #[test]
    fn an_attempt_stored_before_usage_still_reads() {
        let mut timing = TaskTiming::default();
        timing.begin_attempt(Duration::ZERO, None);
        let mut value = serde_json::to_value(&timing).unwrap();
        assert!(
            value["attempts"][0].get("usage").is_none(),
            "left out when unknown"
        );
        value["attempts"][0]
            .as_object_mut()
            .unwrap()
            .remove("usage");

        let read: TaskTiming = serde_json::from_value(value).unwrap();

        assert_eq!(read.attempts[0].usage, None);
    }

    #[test]
    fn an_ended_attempt_keeps_its_outcome() {
        let mut timing = TaskTiming::default();
        timing.begin_attempt(Duration::ZERO, None);
        timing.end(AttemptOutcome::Cancelled);
        timing.end(AttemptOutcome::Failed(FailureKind::Agent));

        assert_eq!(timing.attempts[0].outcome, AttemptOutcome::Cancelled);
        assert!(timing.running().is_none());
    }

    #[test]
    fn failure_kinds_come_from_the_error_type() {
        let cases = [
            (
                SystemError::Task(TaskError::ValidationFailed {
                    reasons: vec!["Tests: failed".into()],
                    is_fatal: true,
                }),
                FailureKind::Checks,
            ),
            (
                SystemError::Task(TaskError::Timeout(Duration::from_secs(1))),
                FailureKind::Deadline,
            ),
            (
                SystemError::Task(TaskError::Interrupted),
                FailureKind::Interrupted,
            ),
            (
                SystemError::LLM(koteli_shared::error::LLMError::provider_error(
                    "inferx",
                    koteli_shared::error::ProviderErrorKind::RateLimit,
                    Some(429),
                    None,
                    "all replicas at capacity",
                )),
                FailureKind::Provider,
            ),
            (
                SystemError::LLM(koteli_shared::error::LLMError::provider_error(
                    "inferx",
                    koteli_shared::error::ProviderErrorKind::Auth,
                    Some(401),
                    None,
                    "bad key",
                )),
                FailureKind::Agent,
            ),
            (
                SystemError::Agent(AgentError::SpawnFailed("no model".into())),
                FailureKind::Agent,
            ),
            (
                SystemError::Repository(RepoError::MergeConflict {
                    path: PathBuf::from("src/lib.rs"),
                    details: "changed since read".into(),
                }),
                FailureKind::Commit,
            ),
            (
                SystemError::Internal("broken".into()),
                FailureKind::Internal,
            ),
        ];
        for (error, kind) in cases {
            assert_eq!(FailureKind::of(&error), kind, "{error}");
        }
    }
}
