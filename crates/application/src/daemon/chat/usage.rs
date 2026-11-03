//! What daemon chat turns spent on models since the daemon started.
//!
//! WHY apart from task usage: a delegated task's agents record their own
//! usage per attempt; these are the chat agents' own provider calls, which
//! no task holds.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use koteli_shared::context::{LlmUsage, LlmUsageStatus};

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
    /// Add one provider call to `model`'s totals.
    pub(crate) fn record(&self, model: &str, usage: &LlmUsage) {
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
}
