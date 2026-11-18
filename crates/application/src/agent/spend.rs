//! What each task's worker attempts spent, read by the parent that gave the
//! task its share (ADR-0013, AO3b; Roadmap 4.1).
//!
//! WHY in process: the runtime counts no tokens per task, and the factory
//! that builds every attempt's meter is the one place that sees them all.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use koteli_agents::ChildSpend;
use koteli_core::tool_loop::TokenMeter;
use koteli_shared::id::TaskId;

use super::plan_log::PLAN_LOG_CAPACITY;
use super::reviewer::ReviewSpend;

/// Each task's worker attempts, with the reviews of the task.
#[derive(Clone)]
pub struct TaskSpend {
    attempts: Arc<Mutex<Attempts>>,
    reviews: ReviewSpend,
}

#[derive(Default)]
struct Attempts {
    by_task: HashMap<TaskId, Vec<Attempt>>,
    /// Insertion order, oldest first, for the bound.
    order: VecDeque<TaskId>,
}

struct Attempt {
    /// The worker's meter; `None` for a coordinator, which spends through
    /// its children.
    meter: Option<Arc<TokenMeter>>,
    /// What the policy gateway spent before the attempt started.
    gateway_tokens: u64,
    /// A coordinator attempt's children, whose spend is the attempt's.
    ///
    /// WHY never a worker's: a worker's sub-tasks are paid from its meter
    /// (their shares are reserved there), so counting them again would
    /// charge them twice.
    children: Vec<TaskId>,
}

/// How deep the roll-up follows children; deeper than any spawn depth the
/// runtime admits, and a stop for a corrupt cycle.
const ROLL_UP_DEPTH: usize = 8;

impl TaskSpend {
    /// A record that adds what `reviews` holds for a task to its attempts.
    pub fn new(reviews: ReviewSpend) -> Self {
        Self {
            attempts: Arc::default(),
            reviews,
        }
    }

    /// Records one worker attempt of `task`: its meter and the gateway's
    /// tokens charged to it.
    pub fn record(&self, task: TaskId, meter: Arc<TokenMeter>, gateway_tokens: u64) {
        self.push(task, Some(meter), gateway_tokens);
    }

    /// Records one coordinator attempt of `task` and the gateway's tokens
    /// charged to it; its children are linked as they are built.
    pub fn record_coordinator(&self, task: TaskId, gateway_tokens: u64) {
        self.push(task, None, gateway_tokens);
    }

    /// Counts `child`'s spend toward `parent`'s latest attempt when that
    /// attempt is a coordinator's; a worker's sub-tasks are already in its
    /// meter.
    pub fn link_child(&self, parent: TaskId, child: TaskId) {
        let mut attempts = self.lock();
        if let Some(latest) = attempts
            .by_task
            .get_mut(&parent)
            .and_then(|attempts| attempts.last_mut())
            .filter(|attempt| attempt.meter.is_none())
            && !latest.children.contains(&child)
        {
            latest.children.push(child);
        }
    }

    fn push(&self, task: TaskId, meter: Option<Arc<TokenMeter>>, gateway_tokens: u64) {
        let mut attempts = self.lock();
        let task_attempts = attempts.by_task.entry(task).or_default();
        let first = task_attempts.is_empty();
        task_attempts.push(Attempt {
            meter,
            gateway_tokens,
            children: Vec::new(),
        });
        if first {
            attempts.order.push_back(task);
        }
        // WHY bounded: a task no parent reads (a root task) would otherwise
        // stay for the daemon's lifetime.
        while attempts.order.len() > PLAN_LOG_CAPACITY {
            if let Some(oldest) = attempts.order.pop_front() {
                attempts.by_task.remove(&oldest);
            }
        }
    }

    /// What `task`'s recorded attempts spent with their gateway questions,
    /// reviews aside; 0 before its first attempt.
    pub fn attempts_used(&self, task: TaskId) -> u64 {
        self.used_in(&self.lock(), task, ROLL_UP_DEPTH)
    }

    /// `task`'s attempts in `attempts`, a coordinator attempt's children
    /// with their reviews included, followed `depth` levels down.
    fn used_in(&self, attempts: &Attempts, task: TaskId, depth: usize) -> u64 {
        let Some(task_attempts) = attempts.by_task.get(&task) else {
            return 0;
        };
        task_attempts.iter().fold(0u64, |used, attempt| {
            used.saturating_add(self.attempt_used(attempts, attempt, depth))
        })
    }

    /// What one `attempt` spent, a coordinator attempt's children followed
    /// `depth` levels down.
    fn attempt_used(&self, attempts: &Attempts, attempt: &Attempt, depth: usize) -> u64 {
        let children = match depth {
            0 => 0,
            _ => attempt.children.iter().fold(0u64, |sum, child| {
                sum.saturating_add(self.used_in(attempts, *child, depth - 1))
                    .saturating_add(self.reviews.spent(*child))
            }),
        };
        attempt
            .meter
            .as_ref()
            .map_or(0, |meter| meter.used())
            .saturating_add(attempt.gateway_tokens)
            .saturating_add(children)
    }

    /// The fewest tokens one of `task`'s recorded attempts spent, with its
    /// gateway question and children; `None` before its first attempt.
    ///
    /// WHY the cheapest, not the last: a retry is refused when even the
    /// cheapest attempt would not fit, so one that would have been cheaper
    /// than all of them is refused only rarely (I-034 design, B2).
    pub fn cheapest_attempt(&self, task: TaskId) -> Option<u64> {
        let attempts = self.lock();
        attempts
            .by_task
            .get(&task)?
            .iter()
            .map(|attempt| self.attempt_used(&attempts, attempt, ROLL_UP_DEPTH))
            .min()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Attempts> {
        // WHY recover: the map holds meters and counts, and a panic elsewhere
        // must not stop later attempts from being recorded.
        self.attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl ChildSpend for TaskSpend {
    fn used(&self, task: TaskId) -> Option<u64> {
        if !self.lock().by_task.contains_key(&task) {
            return None;
        }
        Some(
            self.attempts_used(task)
                .saturating_add(self.reviews.spent(task)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_used_every_attempt_with_its_gateway_and_review_tokens() {
        let reviews = ReviewSpend::default();
        let spend = TaskSpend::new(reviews.clone());
        let task = TaskId::new();
        let (first, second) = (
            Arc::new(TokenMeter::default()),
            Arc::new(TokenMeter::default()),
        );
        spend.record(task, first.clone(), 300);
        spend.record(task, second.clone(), 0);
        first.record_spent(1_000);
        second.record_spent(2_000);
        assert_eq!(second.reserve(10_000, |left| Some(left / 2)), Ok(4_000));
        reviews.add(task, 50);

        assert_eq!(spend.used(task), Some(7_350));
    }

    #[test]
    fn the_cheapest_attempt_is_the_fewest_tokens_one_attempt_spent() {
        let spend = TaskSpend::new(ReviewSpend::default());
        let task = TaskId::new();
        assert_eq!(spend.cheapest_attempt(task), None, "no attempt yet");
        let (first, second) = (
            Arc::new(TokenMeter::default()),
            Arc::new(TokenMeter::default()),
        );
        spend.record(task, first.clone(), 300);
        spend.record(task, second.clone(), 0);
        first.record_spent(5_000);
        second.record_spent(2_000);
        assert_eq!(spend.cheapest_attempt(task), Some(2_000));
        first.record_spent(1_000);
        assert_eq!(
            spend.cheapest_attempt(task),
            Some(1_300),
            "its gateway question counts"
        );
    }

    #[test]
    fn a_coordinator_attempt_spends_what_its_children_did_and_a_worker_does_not_twice() {
        let reviews = ReviewSpend::default();
        let spend = TaskSpend::new(reviews.clone());
        let (parent, first, second) = (TaskId::new(), TaskId::new(), TaskId::new());
        spend.record_coordinator(parent, 200);
        for (child, spent) in [(first, 1_000), (second, 3_000)] {
            let meter = Arc::new(TokenMeter::default());
            spend.record(child, meter.clone(), 0);
            spend.link_child(parent, child);
            spend.link_child(parent, child);
            meter.record_spent(spent);
        }
        reviews.add(second, 50);

        assert_eq!(spend.attempts_used(parent), 200 + 1_000 + 3_000 + 50);

        // The retry runs on a worker; a sub-task it spawns is paid from its
        // meter, so linking it adds nothing.
        let retry = Arc::new(TokenMeter::default());
        spend.record(parent, retry.clone(), 0);
        retry.record_spent(500);
        assert_eq!(retry.reserve(10_000, |left| Some(left / 2)), Ok(4_750));
        let spawned = TaskId::new();
        let spawned_meter = Arc::new(TokenMeter::default());
        spend.record(spawned, spawned_meter.clone(), 0);
        spend.link_child(parent, spawned);
        spawned_meter.record_spent(4_000);

        assert_eq!(
            spend.attempts_used(parent),
            4_250 + 500 + 4_750,
            "the spawned sub-task is in the worker's reservation, once"
        );
    }

    #[test]
    fn a_task_with_no_recorded_attempt_has_no_known_spend() {
        let reviews = ReviewSpend::default();
        let spend = TaskSpend::new(reviews.clone());
        let task = TaskId::new();
        reviews.add(task, 50);

        assert_eq!(spend.used(task), None, "a review alone is no attempt");
    }

    #[test]
    fn the_oldest_task_is_dropped_past_the_bound() {
        let spend = TaskSpend::new(ReviewSpend::default());
        let oldest = TaskId::new();
        spend.record(oldest, Arc::new(TokenMeter::default()), 0);
        for _ in 0..PLAN_LOG_CAPACITY {
            spend.record(TaskId::new(), Arc::new(TokenMeter::default()), 0);
        }

        assert_eq!(spend.used(oldest), None);
    }
}
