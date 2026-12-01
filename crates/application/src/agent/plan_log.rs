//! The plans the system compiled, kept for the delegation that asked
//! (ADR-0013, slices AO2 and AO5).
//!
//! WHY in process: a journaled event would be a wire change that older
//! clients cannot decode; the delegating chat only needs its own task's
//! plan, which the factory and the delegation pipeline share in memory.
//!
//! What a report shows of a plan also goes into the task's record
//! ([`PlanKeepingStore`], I-021), so a daemon restart keeps it for
//! `task status` and `task stats`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use koteli_core::execution::{
    StoredComplexity, StoredPlan, StoredRoute, StoredTaskRecords, TaskRecord, TaskRecordStore,
    TaskRecordStoreError,
};
use koteli_core::rejected_change::{RejectedChanges, WrittenFile};
use koteli_core::task_complexity::Complexity;
use koteli_shared::id::TaskId;
use tracing::info;

use super::retry_measure::{RetryMeasure, measure};

/// How many tasks' plans are kept; the oldest is dropped past it.
///
/// WHY bounded: a plan no delegation takes (a `task retry`) would
/// otherwise stay for the daemon's lifetime.
pub const PLAN_LOG_CAPACITY: usize = 1_024;

/// One compiled plan, as the report shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRecord {
    pub mode: String,
    pub runs_as: String,
    /// Each step's targets.
    pub steps: Vec<Vec<String>>,
    /// For each step, the steps it waits for (I-051 S4b).
    pub after: Vec<Vec<usize>>,
    /// The rules that decided.
    pub reasons: Vec<String>,
    /// What the rules could not decide.
    pub unresolved: Vec<String>,
    /// What the LLM gateway did; its rationale is model output.
    pub gateway: String,
    /// The tokens the gateway question spent, taken from the task's budget.
    pub gateway_tokens: u64,
    /// Links and path mentions between targets that coupled them, as
    /// `source → target`.
    pub references: Vec<String>,
    /// The task's rule-based complexity, scored beside the plan.
    pub complexity: Option<Complexity>,
    /// The cheaper profile the attempt runs on because its spend budget
    /// capped the routed model; set after the plan, when the budget is
    /// counted.
    pub routed: Option<StoredRoute>,
}

impl PlanRecord {
    /// What a task record keeps of this plan.
    pub fn stored(&self) -> StoredPlan {
        StoredPlan {
            mode: self.mode.clone(),
            runs_as: self.runs_as.clone(),
            steps: self.steps.clone(),
            after: self.after.clone(),
            reasons: self.reasons.clone(),
            unresolved: self.unresolved.clone(),
            complexity: self.complexity.as_ref().map(|complexity| StoredComplexity {
                score: complexity.score(),
                tier: complexity.tier.as_str().to_owned(),
                factors: complexity.factors.iter().map(ToString::to_string).collect(),
            }),
            routed: self.routed.clone(),
        }
    }
}

/// The latest plan compiled for each task, shared by the factory that
/// compiles them and the delegation that reports them.
#[derive(Clone, Default)]
pub struct PlanLog(Arc<Mutex<Plans>>);

#[derive(Default)]
struct Plans {
    records: HashMap<TaskId, PlanRecord>,
    /// Insertion order, oldest first, for the bound.
    order: VecDeque<TaskId>,
    /// Plans a previous run's task records kept, for tasks this run has
    /// not compiled a plan for.
    ///
    /// INVARIANT bounded: filled only at start, from the records the daemon
    /// keeps (its newest finished tasks and the unfinished ones).
    restored: HashMap<TaskId, StoredPlan>,
    /// What each task's last rejected attempt changed, for its retry.
    ///
    /// INVARIANT bounded: kept only for a task `records` holds, and dropped
    /// with its record.
    rejected: HashMap<TaskId, RetryMeasure>,
}

/// The workflow driver hands over each rejected change, measured here for
/// the retry's score.
impl RejectedChanges for PlanLog {
    fn rejected(&self, task: TaskId, files: &[WrittenFile]) {
        let measured = measure(files);
        let mut plans = self.lock();
        if plans.records.contains_key(&task) {
            info!(
                task = %task,
                lines_changed = measured.lines_changed,
                public_api_break = measured.public_api_break,
                "rejected change measured for the retry"
            );
            plans.rejected.insert(task, measured);
        }
    }
}

/// The gate asks for the score of a task's latest plan.
impl koteli_core::completion_gate::TaskScores for PlanLog {
    fn complexity(&self, task: TaskId) -> Option<koteli_core::task_complexity::Complexity> {
        self.get(task).and_then(|plan| plan.complexity)
    }
}

impl PlanLog {
    /// Keep `record` as `task`'s plan; a retry's plan replaces its last.
    pub fn record(&self, task: TaskId, record: PlanRecord) {
        let mut plans = self.lock();
        if plans.records.insert(task, record).is_none() {
            plans.order.push_back(task);
        }
        while plans.order.len() > PLAN_LOG_CAPACITY {
            if let Some(oldest) = plans.order.pop_front() {
                plans.records.remove(&oldest);
                plans.rejected.remove(&oldest);
            }
        }
    }

    /// Keep `route` as the cost route of `task`'s latest plan; nothing
    /// when no plan is kept for it.
    pub fn route(&self, task: TaskId, route: Option<StoredRoute>) {
        if let Some(record) = self.lock().records.get_mut(&task) {
            record.routed = route;
        }
    }

    /// A copy of `task`'s plan, left in the log for its other readers.
    pub fn get(&self, task: TaskId) -> Option<PlanRecord> {
        self.lock().records.get(&task).cloned()
    }

    /// Remove and return `task`'s plan.
    pub fn take(&self, task: TaskId) -> Option<PlanRecord> {
        let mut plans = self.lock();
        let record = plans.records.remove(&task)?;
        plans.order.retain(|kept| *kept != task);
        plans.rejected.remove(&task);
        Some(record)
    }

    /// What `task`'s last rejected attempt changed; zero before any was
    /// rejected.
    pub fn retry_measure(&self, task: TaskId) -> RetryMeasure {
        self.lock().rejected.get(&task).copied().unwrap_or_default()
    }

    /// Keep `plan`, read from `task`'s record, for a task this run has not
    /// planned yet.
    pub fn restore(&self, task: TaskId, plan: StoredPlan) {
        self.lock().restored.insert(task, plan);
    }

    /// What `task`'s record keeps and reports show: the plan this run
    /// compiled, else the one its record kept.
    pub fn shown(&self, task: TaskId) -> Option<StoredPlan> {
        let plans = self.lock();
        match plans.records.get(&task) {
            Some(record) => Some(record.stored()),
            None => plans.restored.get(&task).cloned(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Plans> {
        // WHY recover: the map holds plain values, and a panic elsewhere
        // must not stop every later plan from being recorded.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A task record store that saves each task's plan in its record.
///
/// WHY a wrapper: the runtime writes the records from its own events and
/// knows nothing of plans, which the behavior factory compiles; the plan
/// is attached here, as the record is saved.
pub struct PlanKeepingStore {
    inner: Arc<dyn TaskRecordStore>,
    plans: PlanLog,
}

impl PlanKeepingStore {
    pub fn new(inner: Arc<dyn TaskRecordStore>, plans: PlanLog) -> Self {
        Self { inner, plans }
    }
}

#[async_trait]
impl TaskRecordStore for PlanKeepingStore {
    async fn save(&self, record: &TaskRecord) -> Result<(), TaskRecordStoreError> {
        match self.plans.shown(record.task.id) {
            Some(plan) => {
                let mut record = record.clone();
                record.plan = Some(plan);
                self.inner.save(&record).await
            }
            None => self.inner.save(record).await,
        }
    }

    async fn list(&self) -> Result<StoredTaskRecords, TaskRecordStoreError> {
        self.inner.list().await
    }

    async fn remove(&self, task_id: TaskId) -> Result<(), TaskRecordStoreError> {
        self.inner.remove(task_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(mode: &str) -> PlanRecord {
        PlanRecord {
            mode: mode.into(),
            runs_as: "worker".into(),
            steps: vec![vec!["src/a.rs".into()]],
            reasons: vec!["one writable target".into()],
            unresolved: Vec::new(),
            gateway: "not asked".into(),
            gateway_tokens: 0,
            references: Vec::new(),
            complexity: None,
            routed: None,
            after: Vec::new(),
        }
    }

    #[test]
    fn a_retry_replaces_the_plan_and_take_removes_it() {
        let log = PlanLog::default();
        let task = TaskId::new();
        log.record(task, plan("single"));
        log.record(task, plan("small-multi-agent"));

        assert_eq!(log.get(task), Some(plan("small-multi-agent")));
        assert_eq!(log.get(task), Some(plan("small-multi-agent")), "kept");
        assert_eq!(log.take(task), Some(plan("small-multi-agent")));
        assert_eq!(log.take(task), None);
        assert!(log.lock().order.is_empty());
    }

    #[test]
    fn past_its_bound_the_log_drops_the_oldest_plan() {
        let log = PlanLog::default();
        let first = TaskId::new();
        log.record(first, plan("single"));
        for _ in 0..PLAN_LOG_CAPACITY {
            log.record(TaskId::new(), plan("single"));
        }

        assert_eq!(log.take(first), None);
        assert_eq!(log.lock().records.len(), PLAN_LOG_CAPACITY);
    }

    /// Keeps what it was given, for a test to read back.
    #[derive(Default)]
    struct RememberingStore(Mutex<HashMap<TaskId, TaskRecord>>);

    #[async_trait]
    impl TaskRecordStore for RememberingStore {
        async fn save(&self, record: &TaskRecord) -> Result<(), TaskRecordStoreError> {
            self.0
                .lock()
                .unwrap()
                .insert(record.task.id, record.clone());
            Ok(())
        }

        async fn list(&self) -> Result<StoredTaskRecords, TaskRecordStoreError> {
            Ok(StoredTaskRecords {
                records: self.0.lock().unwrap().values().cloned().collect(),
                unreadable: Vec::new(),
            })
        }

        async fn remove(&self, task_id: TaskId) -> Result<(), TaskRecordStoreError> {
            self.0.lock().unwrap().remove(&task_id);
            Ok(())
        }
    }

    fn task() -> koteli_shared::task::Task {
        koteli_shared::task::Task {
            id: TaskId::new(),
            description: "plan keeping".into(),
            kind: "implement".into(),
            state: koteli_shared::task::TaskState::Running,
            priority: 100,
            dependencies: Vec::new(),
            owner: None,
            context_refs: Vec::new(),
            budget: Default::default(),
            created_at: chrono::Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: Default::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    #[tokio::test]
    async fn a_saved_record_keeps_the_plan_compiled_for_its_task() {
        let inner = Arc::new(RememberingStore::default());
        let log = PlanLog::default();
        let store = PlanKeepingStore::new(inner.clone(), log.clone());
        let (planned, unplanned) = (task(), task());
        log.record(planned.id, plan("small-multi-agent"));

        store.save(&TaskRecord::new(planned.clone())).await.unwrap();
        store
            .save(&TaskRecord::new(unplanned.clone()))
            .await
            .unwrap();

        let saved = inner.0.lock().unwrap();
        assert_eq!(
            saved[&planned.id].plan,
            Some(plan("small-multi-agent").stored())
        );
        assert_eq!(saved[&unplanned.id].plan, None);
    }

    #[tokio::test]
    async fn a_restored_plan_is_shown_and_saved_again_until_this_run_plans_the_task() {
        let inner = Arc::new(RememberingStore::default());
        let log = PlanLog::default();
        let store = PlanKeepingStore::new(inner.clone(), log.clone());
        let restored = task();
        let kept = plan("single").stored();
        log.restore(restored.id, kept.clone());

        assert_eq!(log.shown(restored.id), Some(kept.clone()));
        // WHY: an interrupted task's record is saved again as failed at
        // start; that save must not drop the plan its record held.
        store
            .save(&TaskRecord::new(restored.clone()))
            .await
            .unwrap();
        assert_eq!(inner.0.lock().unwrap()[&restored.id].plan, Some(kept));

        log.record(restored.id, plan("full-orchestrated"));
        assert_eq!(
            log.shown(restored.id),
            Some(plan("full-orchestrated").stored())
        );
    }

    #[test]
    fn the_gate_reads_the_score_of_a_tasks_latest_plan() {
        use koteli_core::completion_gate::TaskScores;

        let log = PlanLog::default();
        let planned = task();
        let scored = |thousandths| Complexity {
            thousandths,
            tier: koteli_core::task_complexity::ModelTier::for_score(thousandths),
            factors: Vec::new(),
        };
        assert_eq!(log.complexity(planned.id), None, "no plan yet");

        let mut first = plan("single");
        first.complexity = Some(scored(120));
        log.record(planned.id, first);
        let mut retry = plan("single");
        retry.complexity = Some(scored(850));
        log.record(planned.id, retry);

        assert_eq!(log.complexity(planned.id), Some(scored(850)));
        assert_eq!(log.complexity(task().id), None, "another task");
    }

    #[test]
    fn a_rejected_change_is_measured_for_a_planned_task_until_its_record_goes() {
        use koteli_core::rejected_change::{RejectedChanges, WrittenFile};

        let log = PlanLog::default();
        let planned = task();
        let unplanned = task();
        let files = [WrittenFile {
            path: "src/a.rs".into(),
            before: Some(b"a\n".to_vec()),
            after: Some(b"b\nc\n".to_vec()),
        }];
        log.record(planned.id, plan("single"));

        log.rejected(planned.id, &files);
        log.rejected(unplanned.id, &files);

        assert_eq!(log.retry_measure(planned.id).lines_changed, 3);
        assert_eq!(log.retry_measure(unplanned.id), RetryMeasure::default());
        log.take(planned.id);
        assert_eq!(log.retry_measure(planned.id), RetryMeasure::default());
    }

    #[test]
    fn a_stored_plan_formats_the_complexity_as_reports_do() {
        let mut record = plan("single");
        record.complexity = Some(Complexity {
            thousandths: 160,
            tier: koteli_core::task_complexity::ModelTier::Fast,
            factors: vec![koteli_core::task_complexity::ComplexityFactor {
                name: "files",
                measured: 2,
                thousandths: 62,
            }],
        });
        let stored = record.stored();
        let complexity = stored.complexity.unwrap();
        assert_eq!(complexity.score, "0.16");
        assert_eq!(complexity.tier, "fast");
        assert_eq!(complexity.factors, vec!["files 2 (+0.06)".to_owned()]);
    }
}
