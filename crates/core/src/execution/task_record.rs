//! Task records: each unfinished task, kept so a daemon restart can report
//! it instead of losing it (ADR-0014, S7a).
//!
//! A record holds the task and the state it last reached. While the task is
//! unfinished that is all, until it ends or the daemon stops: then the record
//! also keeps the checks it was judged on and where its time went, so a
//! restart can still show them.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koteli_shared::id::TaskId;
use koteli_shared::task::Task;
use serde::{Deserialize, Serialize};

use crate::runtime::TaskTiming;
use crate::snapshot_pins::CommittedFile;
use crate::validation::ValidationResult;

/// The record schema this build writes and the only one it reads.
pub const TASK_RECORD_VERSION: u32 = 1;

/// One task as last saved.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecord {
    /// Always [`TASK_RECORD_VERSION`] for records this build writes.
    pub record_version: u32,
    pub task: Task,
    pub saved_at: DateTime<Utc>,
    /// The checks of the task's latest validated attempt, once it ended or
    /// the daemon stopped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<ValidationResult>,
    /// Where the task's time went, once it ended or the daemon stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<TaskTiming>,
    /// The plan the system last compiled for the task, as reports show it.
    ///
    /// WHY optional within version 1 (approved 2026-11-13, I-021): every
    /// record written before it still decodes, and a record without a plan
    /// is written exactly as before, so only a record that has one is
    /// refused by an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<StoredPlan>,
    /// The files the task's commit changed, with the hash each held after
    /// it, so `task status` can tell when they changed since (`STALE`).
    ///
    /// WHY optional within version 1 (approved 2026-11-18, I-033 S4), as
    /// `plan` is: a record without it decodes and is written as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub committed: Vec<CommittedFile>,
    /// The id of the commit that merged the task, so the world names the
    /// version it made exactly (I-061 S4).
    ///
    /// WHY optional within version 1 (approved 2026-11-27, I-061 S1), as
    /// `plan` and `committed` are: a record without it decodes and is
    /// written as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// A compiled plan as a task record keeps it: what `task status` and
/// `task stats` read, not the gateway's model output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredPlan {
    /// `single`, `small-multi-agent`, or `full-orchestrated`.
    pub mode: String,
    /// `worker` or `coordinator`.
    pub runs_as: String,
    /// Each step's targets, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Vec<String>>,
    /// For each step, the steps it waits for (I-051 S4b); left out when no
    /// step waits, so such a record reads in older daemons as before.
    #[serde(default, skip_serializing_if = "no_step_waits")]
    pub after: Vec<Vec<usize>>,
    /// The rules that decided.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// What the rules could not decide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
    /// The rule-based complexity scored beside the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complexity: Option<StoredComplexity>,
    /// The cheaper profile the attempt ran on because its spend budget
    /// capped the routed model (I-040); absent when it was not routed down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed: Option<StoredRoute>,
}

/// Why an attempt ran on a cheaper profile than the one it was routed to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredRoute {
    /// The profile the attempt ran on.
    pub profile: String,
    /// The profile it was routed to before its budget was counted.
    pub from: String,
    /// What the budget had left and the token cap it buys on each model.
    pub reason: String,
}

/// A task's complexity as a record keeps it, already formatted.
///
/// WHY text: the live factors name themselves with `&'static str`, and a
/// record only has to show them again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredComplexity {
    /// From `0.00` to `1.00`, two decimals.
    pub score: String,
    /// `fast`, `balanced`, or `powerful`.
    pub tier: String,
    /// Each factor that added to the score, as `files 2 (+0.06)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub factors: Vec<String>,
}

impl TaskRecord {
    /// The record of an unfinished task.
    pub fn new(task: Task) -> Self {
        Self {
            record_version: TASK_RECORD_VERSION,
            task,
            saved_at: Utc::now(),
            checks: Vec::new(),
            timing: None,
            plan: None,
            committed: Vec::new(),
            commit: None,
        }
    }

    /// This record, keeping the id of the commit that merged its task.
    pub fn with_commit(mut self, commit: Option<String>) -> Self {
        self.commit = commit;
        self
    }

    /// This record, keeping the files its task committed.
    pub fn with_committed(mut self, committed: Vec<CommittedFile>) -> Self {
        self.committed = committed;
        self
    }

    /// The record of a task that ended, with its evidence.
    pub fn finished(task: Task, checks: Vec<ValidationResult>, timing: Option<TaskTiming>) -> Self {
        Self {
            checks,
            timing,
            ..Self::new(task)
        }
    }

    /// The record of a task a daemon's stop interrupted: its state is still
    /// unfinished, and it keeps the evidence it had gathered.
    pub fn interrupted(
        task: Task,
        checks: Vec<ValidationResult>,
        timing: Option<TaskTiming>,
    ) -> Self {
        Self::finished(task, checks, timing)
    }

    /// Decode a stored record, refusing any schema but
    /// [`TASK_RECORD_VERSION`].
    ///
    /// WHY the version first: a newer schema may keep a field's name and
    /// change its meaning.
    pub fn decode(bytes: &[u8]) -> Result<Self, TaskRecordDecodeError> {
        #[derive(Deserialize)]
        struct Version {
            record_version: u32,
        }
        let version: Version = serde_json::from_slice(bytes)
            .map_err(|error| TaskRecordDecodeError::Malformed(error.to_string()))?;
        if version.record_version != TASK_RECORD_VERSION {
            return Err(TaskRecordDecodeError::UnsupportedVersion(
                version.record_version,
            ));
        }
        serde_json::from_slice(bytes)
            .map_err(|error| TaskRecordDecodeError::Malformed(error.to_string()))
    }

    pub fn encode(&self) -> Result<Vec<u8>, TaskRecordDecodeError> {
        serde_json::to_vec_pretty(self)
            .map_err(|error| TaskRecordDecodeError::Malformed(error.to_string()))
    }
}

/// A stored record that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskRecordDecodeError {
    #[error("task record version {0} is not supported (expected {TASK_RECORD_VERSION})")]
    UnsupportedVersion(u32),
    #[error("task record is malformed: {0}")]
    Malformed(String),
}

/// Durable storage for one record per task.
///
/// WHY no revisions, unlike [`super::ExecutionStore`]: one writer task saves
/// every record in order, and the last save is the truth.
#[async_trait]
pub trait TaskRecordStore: Send + Sync {
    /// Store `record` as its task's latest.
    async fn save(&self, record: &TaskRecord) -> Result<(), TaskRecordStoreError>;

    /// Every stored record, with unreadable ones reported beside them.
    async fn list(&self) -> Result<StoredTaskRecords, TaskRecordStoreError>;

    /// Forget the task's record; removing a missing one is not an error.
    async fn remove(&self, task_id: TaskId) -> Result<(), TaskRecordStoreError>;
}

/// The result of [`TaskRecordStore::list`].
#[derive(Debug, Default)]
pub struct StoredTaskRecords {
    pub records: Vec<TaskRecord>,
    /// WHY kept apart: one corrupt file must not hide every other task, nor
    /// be skipped silently.
    pub unreadable: Vec<TaskRecordStoreError>,
}

/// Why a task record operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskRecordStoreError {
    #[error("task record {key} cannot be used: {source}")]
    Unreadable {
        key: String,
        source: TaskRecordDecodeError,
    },
    #[error("task record {key} holds {found}, not the task it is stored for")]
    Misplaced { key: String, found: TaskId },
    #[error("task record store failed while {operation}: {reason}")]
    Io { operation: String, reason: String },
}

/// Whether no step of a plan waits for another.
fn no_step_waits(after: &[Vec<usize>]) -> bool {
    after.iter().all(Vec::is_empty)
}

#[cfg(test)]
pub(crate) mod tests {
    use koteli_shared::task::{TaskBudget, TaskState};

    use super::*;

    pub(crate) fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "fix the parser".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 100,
            dependencies: Vec::new(),
            owner: None,
            context_refs: Vec::new(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: Default::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: Some("conversation-1".into()),
            parent: None,
            resumes: None,
        }
    }

    #[test]
    fn a_record_round_trips() {
        let record = TaskRecord::new(task());
        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(decoded.task.id, record.task.id);
        assert_eq!(decoded.task.state, TaskState::Running);
        assert_eq!(decoded.task.session.as_deref(), Some("conversation-1"));
    }

    fn plan() -> StoredPlan {
        StoredPlan {
            mode: "small-multi-agent".into(),
            runs_as: "coordinator".into(),
            steps: vec![vec!["src/a.rs".into()], vec!["src/b.rs".into()]],
            reasons: vec!["two uncoupled targets".into()],
            unresolved: Vec::new(),
            complexity: Some(StoredComplexity {
                score: "0.16".into(),
                tier: "fast".into(),
                factors: vec!["files 2 (+0.06)".into()],
            }),
            routed: None,
            after: Vec::new(),
        }
    }

    #[test]
    fn a_record_keeps_its_plan_and_one_without_writes_no_plan_field() {
        let mut record = TaskRecord::new(task());
        record.plan = Some(plan());
        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(decoded.plan, Some(plan()));

        // WHY: a record with no plan must stay readable by a daemon that
        // predates the field.
        let bare = serde_json::to_value(TaskRecord::new(task())).unwrap();
        assert!(bare.get("plan").is_none(), "{bare}");
    }

    #[test]
    fn a_record_keeps_its_step_order_and_one_without_writes_no_field() {
        let mut ordered = plan();
        ordered.after = vec![vec![], vec![0]];
        let mut record = TaskRecord::new(task());
        record.plan = Some(ordered.clone());
        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(decoded.plan, Some(ordered));

        // WHY: a plan with no waiting step must stay readable by a daemon
        // that predates the field.
        let mut unordered = TaskRecord::new(task());
        unordered.plan = Some(plan());
        let bare = serde_json::to_value(&unordered).unwrap();
        assert!(bare["plan"].get("after").is_none(), "{bare}");
    }

    #[test]
    fn a_record_keeps_its_cost_route_and_one_not_routed_down_writes_no_route_field() {
        let mut record = TaskRecord::new(task());
        record.plan = Some(plan());
        let unrouted = serde_json::to_value(&record).unwrap();
        assert!(unrouted["plan"].get("routed").is_none(), "{unrouted}");

        let mut routed = plan();
        routed.routed = Some(StoredRoute {
            profile: "fast".into(),
            from: "powerful".into(),
            reason: "$0.2500 left: 25000 tokens on powerful-model, 200000 on fast-model".into(),
        });
        record.plan = Some(routed.clone());
        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(decoded.plan, Some(routed));
    }

    #[test]
    fn a_record_keeps_its_commit_id_and_one_without_writes_no_field() {
        let record = TaskRecord::new(task()).with_commit(Some("commit-1".into()));
        let encoded = serde_json::to_value(&record).unwrap();
        assert_eq!(encoded["commit"], "commit-1");
        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(decoded.commit.as_deref(), Some("commit-1"));

        let plain = serde_json::to_value(TaskRecord::new(task())).unwrap();
        assert!(plain.get("commit").is_none(), "{plain}");
        let older = TaskRecord::decode(&serde_json::to_vec(&plain).unwrap()).unwrap();
        assert_eq!(older.commit, None);
    }

    #[test]
    fn a_record_keeps_its_committed_files_and_one_without_writes_no_field() {
        let committed = vec![
            CommittedFile {
                path: "src/a.rs".into(),
                hash: Some("abc".into()),
            },
            CommittedFile {
                path: "src/gone.rs".into(),
                hash: None,
            },
        ];
        let record = TaskRecord::new(task()).with_committed(committed.clone());
        let encoded = serde_json::to_value(&record).unwrap();
        assert_eq!(
            encoded["committed"],
            serde_json::json!([{"path": "src/a.rs", "hash": "abc"}, {"path": "src/gone.rs", "hash": null}])
        );
        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(decoded.committed, committed);

        // WHY: a record with nothing committed must stay readable by a
        // daemon that predates the field.
        let bare = serde_json::to_value(TaskRecord::new(task())).unwrap();
        assert!(bare.get("committed").is_none(), "{bare}");
        assert!(
            TaskRecord::decode(V1_FIXTURE.as_bytes())
                .unwrap()
                .committed
                .is_empty()
        );
    }

    #[test]
    fn a_resumed_task_keeps_what_it_resumes_and_another_writes_no_field() {
        let original = TaskId::new();
        let mut resumed = task();
        resumed.resumes = Some(original);
        let record = TaskRecord::new(resumed);
        let encoded = serde_json::to_value(&record).unwrap();
        assert_eq!(encoded["task"]["resumes"], serde_json::json!(original));
        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(decoded.task.resumes, Some(original));

        // WHY: a task not resumed at start must stay readable by a daemon
        // that predates the field (ADR-0017).
        let bare = serde_json::to_value(TaskRecord::new(task())).unwrap();
        assert!(bare["task"].get("resumes").is_none(), "{bare}");
        assert!(
            TaskRecord::decode(V1_FIXTURE.as_bytes())
                .unwrap()
                .task
                .resumes
                .is_none()
        );
    }

    #[test]
    fn a_committed_file_with_an_unknown_field_is_refused() {
        let record = TaskRecord::new(task()).with_committed(vec![CommittedFile {
            path: "src/a.rs".into(),
            hash: None,
        }]);
        let mut value = serde_json::to_value(&record).unwrap();
        value["committed"][0]["mode"] = "0644".into();
        assert!(matches!(
            TaskRecord::decode(&serde_json::to_vec(&value).unwrap()),
            Err(TaskRecordDecodeError::Malformed(_))
        ));
    }

    #[test]
    fn a_plan_with_an_unknown_field_is_refused() {
        let mut record = TaskRecord::new(task());
        record.plan = Some(plan());
        let mut value = serde_json::to_value(&record).unwrap();
        value["plan"]["rationale"] = "model output".into();
        assert!(matches!(
            TaskRecord::decode(&serde_json::to_vec(&value).unwrap()),
            Err(TaskRecordDecodeError::Malformed(_))
        ));
    }

    #[test]
    fn another_version_unknown_fields_and_torn_files_are_refused() {
        let mut value = serde_json::to_value(TaskRecord::new(task())).unwrap();
        value["record_version"] = 2.into();
        assert_eq!(
            TaskRecord::decode(&serde_json::to_vec(&value).unwrap()).unwrap_err(),
            TaskRecordDecodeError::UnsupportedVersion(2)
        );

        value["record_version"] = 1.into();
        value["resume_hint"] = "later".into();
        assert!(matches!(
            TaskRecord::decode(&serde_json::to_vec(&value).unwrap()),
            Err(TaskRecordDecodeError::Malformed(_))
        ));

        let bytes = TaskRecord::new(task()).encode().unwrap();
        assert!(matches!(
            TaskRecord::decode(&bytes[..bytes.len() / 2]),
            Err(TaskRecordDecodeError::Malformed(_))
        ));
    }

    /// A version 1 record as this build first wrote it. WHY pinned: the
    /// record embeds `Task`'s serde shape, so a change to `Task` that old
    /// records no longer decode under must fail here first.
    const V1_FIXTURE: &str = r#"{"record_version":1,"task":{"id":"00000000-0000-0000-0000-000000000001","description":"fix the parser","kind":"implement","state":"Running","priority":100,"dependencies":[],"owner":null,"context_refs":[],"budget":{"max_tokens":4000,"max_duration_secs":120,"max_retries":3},"created_at":"2026-11-03T00:00:00Z","deadline":null,"agent_profile":null,"tool_permissions":{"write":true,"read":true,"bash":false,"web":true},"session":"conversation-1","brief":{"risk":{"level":"low"}}},"saved_at":"2026-11-03T00:00:05Z"}"#;

    #[test]
    fn a_version_1_record_still_decodes() {
        let record = TaskRecord::decode(V1_FIXTURE.as_bytes()).unwrap();
        assert_eq!(
            record.task.id.to_string(),
            "task-00000000-0000-0000-0000-000000000001"
        );
        assert_eq!(record.task.state, TaskState::Running);
        assert_eq!(record.task.session.as_deref(), Some("conversation-1"));
        assert_eq!(record.saved_at.to_rfc3339(), "2026-11-03T00:00:05+00:00");
        assert_eq!(record.plan, None, "a record from before plans has none");
    }

    /// F21: a task's `model` is kept across a save, and a record from
    /// before it decodes with none, which runs the profile's model.
    #[test]
    fn a_task_model_round_trips_and_an_older_record_has_none() {
        let old = TaskRecord::decode(V1_FIXTURE.as_bytes()).unwrap();
        assert_eq!(old.task.model, None);

        let mut task = old.task.clone();
        task.model = Some("lm-studio/qwen".into());
        let encoded = TaskRecord::new(task).encode().unwrap();
        let decoded = TaskRecord::decode(&encoded).unwrap();
        assert_eq!(decoded.task.model.as_deref(), Some("lm-studio/qwen"));

        let unset = String::from_utf8(TaskRecord::new(old.task).encode().unwrap()).unwrap();
        assert!(!unset.contains("\"model\""), "no model, no field: {unset}");
    }

    /// I-083 R1: a task's `model_profile` is kept across a save, and a
    /// record from before it decodes with none.
    #[test]
    fn a_task_model_profile_round_trips_and_an_older_record_has_none() {
        let old = TaskRecord::decode(V1_FIXTURE.as_bytes()).unwrap();
        assert_eq!(old.task.model_profile, None);

        let mut task = old.task.clone();
        task.model_profile = Some("architect".into());
        let encoded = TaskRecord::new(task).encode().unwrap();
        let decoded = TaskRecord::decode(&encoded).unwrap();
        assert_eq!(decoded.task.model_profile.as_deref(), Some("architect"));

        let unset = String::from_utf8(TaskRecord::new(old.task).encode().unwrap()).unwrap();
        assert!(
            !unset.contains("\"model_profile\""),
            "no profile, no field: {unset}"
        );
    }

    /// A version 1 record with the plan I-021 added. WHY pinned: older
    /// records omit the field, and this one fixes its names.
    const V1_WITH_PLAN_FIXTURE: &str = r#"{"record_version":1,"task":{"id":"00000000-0000-0000-0000-000000000002","description":"split the parser","kind":"implement","state":"Merged","priority":100,"dependencies":[],"owner":null,"context_refs":[],"budget":{"max_tokens":4000,"max_duration_secs":120,"max_retries":3},"created_at":"2026-11-13T00:00:00Z","deadline":null,"agent_profile":null,"tool_permissions":{"write":true,"read":true,"bash":false,"web":true},"session":"conversation-1","brief":{"risk":{"level":"low"}}},"saved_at":"2026-11-13T00:00:05Z","plan":{"mode":"small-multi-agent","runs_as":"coordinator","steps":[["src/a.rs"],["src/b.rs"]],"reasons":["two uncoupled targets"],"complexity":{"score":"0.16","tier":"fast","factors":["files 2 (+0.06)"]}}}"#;

    #[test]
    fn a_version_1_record_with_a_plan_decodes() {
        let record = TaskRecord::decode(V1_WITH_PLAN_FIXTURE.as_bytes()).unwrap();
        assert_eq!(record.plan, Some(plan()));
    }

    #[test]
    fn a_finished_record_keeps_its_checks_and_timing() {
        use crate::runtime::{AttemptOutcome, AttemptTiming};
        use crate::validation::CheckRun;
        use std::time::Duration;

        let mut task = task();
        task.state = TaskState::Merged;
        let checks = vec![
            ValidationResult::passed("TypeCheck", true).with_run(CheckRun {
                duration_ms: 3_000,
                timed_out: false,
                model_tokens: None,
                model_call: None,
            }),
        ];
        let timing = TaskTiming {
            queued: Some(Duration::from_millis(40)),
            attempts: vec![AttemptTiming {
                agent: Some(Duration::from_secs(12)),
                human_wait: Duration::ZERO,
                workflow: Some(Duration::from_secs(4)),
                checks: checks.clone(),
                outcome: AttemptOutcome::Committed,
                change_checks: None,
                usage: Some(crate::usage::AttemptUsage {
                    model: Some("deepseek-chat".into()),
                    model_calls: 4,
                    input_tokens: 9_000,
                    cached_input_tokens: 6_000,
                    first_call_input_tokens: Some(1_900),
                    review_tokens: 700,
                    ..Default::default()
                }),
                stale: vec![koteli_shared::event::StaleRead {
                    by_task: TaskId::new(),
                    paths: vec!["src/lib.rs".into()],
                    affected: vec![koteli_shared::event::ReadDependency {
                        path: "src/main.rs".into(),
                        depends_on: "src/lib.rs".into(),
                        line: 3,
                        via: None,
                    }],
                }],
                questions: Vec::new(),
                chat_stale: vec![koteli_shared::event::ChatStaleRead {
                    by_session: "chat-1".into(),
                    paths: vec!["src/lib.rs".into()],
                    affected: Vec::new(),
                }],
                world_version: None,
                assumptions: Vec::new(),
                steers: Vec::new(),
            }],
        };
        let record = TaskRecord::finished(task, checks.clone(), Some(timing.clone()));

        let decoded = TaskRecord::decode(&record.encode().unwrap()).unwrap();

        assert_eq!(decoded.checks, checks);
        assert_eq!(decoded.timing, Some(timing));
    }
}
