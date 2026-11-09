//! The plans the system compiled, kept for the delegation that asked
//! (ADR-0013, slices AO2 and AO5).
//!
//! WHY in process: a journaled event would be a wire change that older
//! clients cannot decode; the delegating chat only needs its own task's
//! plan, which the factory and the delegation pipeline share in memory.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use koteli_core::task_complexity::Complexity;
use koteli_shared::id::TaskId;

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
            }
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
        Some(record)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Plans> {
        // WHY recover: the map holds plain values, and a panic elsewhere
        // must not stop every later plan from being recorded.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
}
