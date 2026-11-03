//! What each attempt of a task spent on models: the record cost per task is
//! measured from (`.agents/plans/2026-10-30-cost-per-task.md`).
//!
//! The runtime records this and decides nothing from it.

use std::sync::{Arc, Mutex, MutexGuard};

use koteli_shared::context::{LlmUsage, LlmUsageStatus};
use serde::{Deserialize, Serialize};

/// One attempt's model calls and the tokens they spent.
///
/// `input_tokens` includes `cached_input_tokens` and `cache_write_tokens`:
/// providers count them as input, and price them apart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptUsage {
    /// The model the agent's calls went to, when it made any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The agent's model calls.
    #[serde(default)]
    pub model_calls: u32,
    /// Calls whose provider reported no usage, so their tokens are estimates.
    #[serde(default)]
    pub estimated_calls: u32,
    /// Tool calls the model asked for.
    #[serde(default)]
    pub tool_calls: u32,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    /// The first call's input: about what the harness sends before any work
    /// (system prompt, tool schemas, the task).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_call_input_tokens: Option<u64>,
    /// What the policy gateway spent planning the attempt.
    #[serde(default)]
    pub gateway_tokens: u64,
    /// What the independent review of the attempt's change spent.
    #[serde(default)]
    pub review_tokens: u64,
}

impl AttemptUsage {
    /// Add one model call that went to `model`.
    pub fn add_call(&mut self, model: &str, usage: &LlmUsage, tool_calls: usize) {
        if self.model.is_none() && !model.is_empty() {
            self.model = Some(model.to_owned());
        }
        let input = usage.input_tokens.unwrap_or_default();
        if self.model_calls == 0 {
            self.first_call_input_tokens = Some(input);
        }
        self.model_calls = self.model_calls.saturating_add(1);
        if usage.status == LlmUsageStatus::Estimated {
            self.estimated_calls = self.estimated_calls.saturating_add(1);
        }
        self.tool_calls = self
            .tool_calls
            .saturating_add(u32::try_from(tool_calls).unwrap_or(u32::MAX));
        self.input_tokens = self.input_tokens.saturating_add(input);
        self.output_tokens = self
            .output_tokens
            .saturating_add(usage.output_tokens.unwrap_or_default());
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(usage.cached_input_tokens.unwrap_or_default());
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(usage.cache_write_tokens.unwrap_or_default());
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(usage.reasoning_tokens.unwrap_or_default());
    }

    /// Every token the attempt spent, the gateway's and the review's
    /// included.
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.reasoning_tokens)
            .saturating_add(self.gateway_tokens)
            .saturating_add(self.review_tokens)
    }

    /// Whether nothing was spent.
    pub fn is_empty(&self) -> bool {
        self.model_calls == 0 && self.gateway_tokens == 0 && self.review_tokens == 0
    }
}

/// An attempt's usage as it accrues, shared by the agent that spends it and
/// the runtime that records it.
///
/// WHY shared rather than returned: a failed attempt returns no output, and
/// what it spent must still be recorded.
#[derive(Debug, Clone, Default)]
pub struct UsageTally {
    usage: Arc<Mutex<AttemptUsage>>,
}

impl UsageTally {
    /// Add one model call that went to `model`.
    pub fn add_call(&self, model: &str, usage: &LlmUsage, tool_calls: usize) {
        self.lock().add_call(model, usage, tool_calls);
    }

    /// Add what the policy gateway spent planning the attempt.
    pub fn add_gateway(&self, tokens: u64) {
        let mut usage = self.lock();
        usage.gateway_tokens = usage.gateway_tokens.saturating_add(tokens);
    }

    /// The usage so far.
    pub fn snapshot(&self) -> AttemptUsage {
        self.lock().clone()
    }

    fn lock(&self) -> MutexGuard<'_, AttemptUsage> {
        // WHY recover: the sum holds plain numbers, and a panic in an agent
        // must not lose what its attempt spent.
        self.usage
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(input: u64, output: u64, cached: u64) -> LlmUsage {
        LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: Some(input),
            output_tokens: Some(output),
            cached_input_tokens: Some(cached),
            ..LlmUsage::default()
        }
    }

    #[test]
    fn calls_add_up_and_the_first_call_marks_the_fixed_payload() {
        let tally = UsageTally::default();
        tally.add_call("deepseek-chat", &exact(1_800, 40, 0), 2);
        tally.add_call("deepseek-chat", &exact(2_100, 60, 1_700), 1);
        tally.add_call("deepseek-chat", &LlmUsage::estimated(2_300, 20), 0);
        tally.add_gateway(300);

        let usage = tally.snapshot();
        assert_eq!(usage.model.as_deref(), Some("deepseek-chat"));
        assert_eq!(usage.model_calls, 3);
        assert_eq!(usage.estimated_calls, 1);
        assert_eq!(usage.tool_calls, 3);
        assert_eq!(usage.input_tokens, 6_200);
        assert_eq!(usage.output_tokens, 120);
        assert_eq!(usage.cached_input_tokens, 1_700);
        assert_eq!(usage.first_call_input_tokens, Some(1_800));
        assert_eq!(usage.gateway_tokens, 300);
        assert_eq!(usage.total_tokens(), 6_620);
    }

    #[test]
    fn an_attempt_that_spent_nothing_is_empty() {
        assert!(AttemptUsage::default().is_empty());
        let tally = UsageTally::default();
        tally.add_gateway(5);
        assert!(!tally.snapshot().is_empty());
    }

    #[test]
    fn a_record_without_newer_fields_reads() {
        let usage: AttemptUsage = serde_json::from_str(r#"{"model_calls":2}"#).unwrap();
        assert_eq!(usage.model_calls, 2);
        assert_eq!(usage.first_call_input_tokens, None);
    }
}
