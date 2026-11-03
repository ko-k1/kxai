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
    meter: Arc<TokenMeter>,
    /// What the policy gateway spent before the attempt started.
    gateway_tokens: u64,
}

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
        let mut attempts = self.lock();
        let task_attempts = attempts.by_task.entry(task).or_default();
        let first = task_attempts.is_empty();
        task_attempts.push(Attempt {
            meter,
            gateway_tokens,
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
        self.lock().by_task.get(&task).map_or(0, |attempts| {
            attempts.iter().fold(0u64, |used, attempt| {
                used.saturating_add(attempt.meter.used())
                    .saturating_add(attempt.gateway_tokens)
            })
        })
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
