//! The usage log: one line per finished task, kept so cost per task can be
//! measured over more tasks than the task records keep
//! (`.agents/plans/2026-10-30-cost-per-task.md`, C3).
//!
//! It records tokens, never money: prices are applied when it is read.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koteli_shared::id::TaskId;
use koteli_shared::task::{Task, TaskState};
use serde::{Deserialize, Serialize};

use crate::runtime::{AttemptOutcome, TaskTiming};
use crate::usage::AttemptUsage;

/// The usage record schema this build writes and the only one it reads.
pub const USAGE_RECORD_VERSION: u32 = 1;

/// What one finished task spent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// Always [`USAGE_RECORD_VERSION`] for records this build writes.
    pub usage_version: u32,
    pub task_id: TaskId,
    /// The task that spawned this one; its cost rolls up into that task's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub kind: String,
    /// The state the task ended in; `Merged` is solved.
    pub state: TaskState,
    pub created_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    /// The task's domain (I-073 S2), which its spend counts toward; absent
    /// in records older builds wrote, which count toward no domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// One per dispatch, in order.
    #[serde(default)]
    pub attempts: Vec<UsageAttempt>,
}

/// One attempt's outcome and what it spent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageAttempt {
    pub outcome: AttemptOutcome,
    /// `None` when the attempt ended before its agent did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AttemptUsage>,
}

impl UsageRecord {
    /// The record of `task`, which ended at `finished_at` after `timing`.
    pub fn of(task: &Task, timing: Option<&TaskTiming>, finished_at: DateTime<Utc>) -> Self {
        Self {
            usage_version: USAGE_RECORD_VERSION,
            task_id: task.id,
            parent: task.parent,
            session: task.session.clone(),
            kind: task.kind.clone(),
            state: task.state,
            created_at: task.created_at,
            finished_at,
            domain: crate::scheduler::domain_of(task),
            attempts: timing
                .map(|timing| {
                    timing
                        .attempts
                        .iter()
                        .map(|attempt| UsageAttempt {
                            outcome: attempt.outcome,
                            usage: attempt.usage.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Whether the task was solved: its change merged.
    pub fn solved(&self) -> bool {
        self.state == TaskState::Merged
    }
}

/// The records a log holds, with how many lines it could not read.
#[derive(Debug, Default)]
pub struct LoggedUsage {
    pub records: Vec<UsageRecord>,
    /// WHY counted, not fatal: a torn last line or a newer schema must not
    /// hide every other task.
    pub unreadable: usize,
}

/// Where finished tasks' usage is appended.
#[async_trait]
pub trait UsageLog: Send + Sync {
    /// Append `record` after every earlier one.
    async fn append(&self, record: &UsageRecord) -> Result<(), UsageLogError>;

    /// Every record so far, oldest first.
    async fn read(&self) -> Result<LoggedUsage, UsageLogError>;
}

/// Why a usage log operation failed.
#[derive(Debug, thiserror::Error)]
#[error("usage log failed while {operation}: {reason}")]
pub struct UsageLogError {
    pub operation: String,
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::runtime::{AttemptTiming, FailureKind};

    #[test]
    fn a_record_keeps_each_attempts_outcome_and_usage() {
        let mut task = crate::execution::task_record::tests::task();
        task.state = TaskState::Merged;
        task.parent = Some(TaskId::new());
        let attempt = |outcome, calls| AttemptTiming {
            agent: Some(Duration::from_secs(1)),
            human_wait: Duration::ZERO,
            workflow: None,
            checks: Vec::new(),
            outcome,
            change_checks: None,
            usage: Some(AttemptUsage {
                model_calls: calls,
                ..AttemptUsage::default()
            }),
            stale: Vec::new(),
            questions: Vec::new(),
            chat_stale: Vec::new(),
            world_version: None,
            assumptions: Vec::new(),
            steers: Vec::new(),
        };
        let timing = TaskTiming {
            queued: None,
            attempts: vec![
                attempt(AttemptOutcome::Failed(FailureKind::Provider), 2),
                attempt(AttemptOutcome::Committed, 3),
            ],
        };

        let record = UsageRecord::of(&task, Some(&timing), Utc::now());
        let read: UsageRecord =
            serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();

        assert_eq!(read, record);
        assert!(read.solved());
        assert_eq!(read.parent, task.parent);
        assert_eq!(read.attempts.len(), 2);
        assert_eq!(read.attempts[1].usage.as_ref().unwrap().model_calls, 3);
    }

    #[test]
    fn a_record_names_its_task_s_domain_and_an_older_one_none() {
        let mut task = crate::execution::task_record::tests::task();
        task.context_refs = vec![koteli_shared::task::ContextRef {
            kind: koteli_shared::task::ContextKind::File,
            id: "crates/auth/src/lib.rs".into(),
            scope: koteli_shared::task::Scope::ReadWrite,
        }];
        let record = UsageRecord::of(&task, None, Utc::now());
        assert_eq!(record.domain.as_deref(), Some("crates/auth"));

        let mut older = serde_json::to_value(&record).unwrap();
        older.as_object_mut().unwrap().remove("domain");
        let read: UsageRecord = serde_json::from_value(older).unwrap();
        assert_eq!(
            read.domain, None,
            "a record an older build wrote counts toward no domain"
        );
    }
}
