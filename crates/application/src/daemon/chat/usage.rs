//! What daemon chat turns spent on models since the daemon started.
//!
//! WHY apart from task usage: a delegated task's agents record their own
//! usage per attempt; these are the chat agents' own provider calls, which
//! no task holds.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use koteli_shared::context::{LlmUsage, LlmUsageStatus};
use koteli_shared::event::ChatTurnOutcome;

/// Totals of every chat provider call that reported usage. `input_tokens`
/// includes the cached and cache-write tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatUsage {
    pub model_calls: u64,
    /// Calls whose provider reported no usage, so their tokens are estimates.
    pub estimated_calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
}

/// The daemon's running [`ChatUsage`] per model, shared by every turn.
#[derive(Clone, Default)]
pub(crate) struct ChatUsageTotals(Arc<Mutex<BTreeMap<String, ChatUsage>>>);

impl ChatUsageTotals {
    /// Add one provider call to `model`'s totals, or to the fallback model's
    /// that answered it.
    pub(crate) fn record(&self, model: &str, usage: &LlmUsage) {
        let model = usage.fallback_model.as_deref().unwrap_or(model);
        let mut models = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let totals = models.entry(model.to_owned()).or_default();
        totals.model_calls += 1;
        if usage.status == LlmUsageStatus::Estimated {
            totals.estimated_calls += 1;
        }
        let add = |total: &mut u64, tokens: Option<u64>| {
            *total = total.saturating_add(tokens.unwrap_or_default());
        };
        add(&mut totals.input_tokens, usage.input_tokens);
        add(&mut totals.output_tokens, usage.output_tokens);
        add(&mut totals.cached_input_tokens, usage.cached_input_tokens);
        add(&mut totals.cache_write_tokens, usage.cache_write_tokens);
        add(&mut totals.reasoning_tokens, usage.reasoning_tokens);
    }

    /// Each model's totals, by model name.
    pub(crate) fn snapshot(&self) -> BTreeMap<String, ChatUsage> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// Upper bounds of the duration buckets, in milliseconds: 0.1 s to 30 min.
pub const DURATION_BUCKETS_MS: [u64; 11] = [
    100, 500, 1_000, 5_000, 10_000, 30_000, 60_000, 120_000, 300_000, 600_000, 1_800_000,
];

/// Durations counted into [`DURATION_BUCKETS_MS`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DurationHistogram {
    /// Observations at or below each bucket's bound.
    pub at_or_below: [u64; DURATION_BUCKETS_MS.len()],
    pub count: u64,
    pub sum_ms: u64,
}

impl DurationHistogram {
    pub fn observe(&mut self, ms: u64) {
        for (bound, below) in DURATION_BUCKETS_MS.iter().zip(&mut self.at_or_below) {
            if ms <= *bound {
                *below += 1;
            }
        }
        self.count += 1;
        self.sum_ms = self.sum_ms.saturating_add(ms);
    }
}

/// How long the daemon's chat agent turns took, by how they ended.
#[derive(Clone, Default)]
pub(crate) struct ChatTurnTimes(Arc<Mutex<BTreeMap<&'static str, DurationHistogram>>>);

impl ChatTurnTimes {
    pub(crate) fn record(&self, outcome: ChatTurnOutcome, took: Duration) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(outcome.as_str())
            .or_default()
            .observe(u64::try_from(took.as_millis()).unwrap_or(u64::MAX));
    }

    /// Each outcome's histogram, by `ChatTurnOutcome::as_str`.
    pub(crate) fn snapshot(&self) -> BTreeMap<&'static str, DurationHistogram> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_add_up_per_model_and_estimates_are_counted() {
        let totals = ChatUsageTotals::default();
        totals.record(
            "big",
            &LlmUsage {
                status: LlmUsageStatus::Exact,
                input_tokens: Some(100),
                output_tokens: Some(20),
                cached_input_tokens: Some(60),
                cache_write_tokens: Some(10),
                reasoning_tokens: Some(5),
                total_tokens: None,
                fallback_model: None,
            },
        );
        totals.record("big", &LlmUsage::estimated(7, 3));
        totals.record("small", &LlmUsage::estimated(1, 1));

        let snapshot = totals.clone().snapshot();
        assert_eq!(
            snapshot["big"],
            ChatUsage {
                model_calls: 2,
                estimated_calls: 1,
                input_tokens: 107,
                output_tokens: 23,
                cached_input_tokens: 60,
                cache_write_tokens: 10,
                reasoning_tokens: 5,
            }
        );
        assert_eq!(snapshot["small"].model_calls, 1);
        assert_eq!(snapshot.len(), 2);
    }

    #[test]
    fn a_duration_falls_in_every_bucket_at_or_above_it() {
        let mut histogram = DurationHistogram::default();
        histogram.observe(100);
        histogram.observe(7_000);
        assert_eq!(histogram.at_or_below[0], 1, "a bound is inclusive");
        assert_eq!(histogram.at_or_below[3], 1);
        assert_eq!(histogram.at_or_below[4], 2);
        assert_eq!((histogram.count, histogram.sum_ms), (2, 7_100));
    }
}
