//! What daemon chat turns spent on models since the daemon started.
//!
//! WHY apart from task usage: a delegated task's agents record their own
//! usage per attempt; these are the chat agents' own provider calls, which
//! no task holds.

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

/// The daemon's running [`ChatUsage`], shared by every turn.
#[derive(Clone, Default)]
pub(crate) struct ChatUsageTotals(Arc<Mutex<ChatUsage>>);

impl ChatUsageTotals {
    /// Add one provider call.
    pub(crate) fn record(&self, usage: &LlmUsage) {
        let mut totals = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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

    pub(crate) fn snapshot(&self) -> ChatUsage {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_add_up_and_estimates_are_counted() {
        let totals = ChatUsageTotals::default();
        totals.record(&LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: Some(100),
            output_tokens: Some(20),
            cached_input_tokens: Some(60),
            cache_write_tokens: Some(10),
            reasoning_tokens: Some(5),
            total_tokens: None,
        });
        totals.record(&LlmUsage::estimated(7, 3));

        assert_eq!(
            totals.clone().snapshot(),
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
    }
}
