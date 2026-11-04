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
    /// The gateway's call, when its provider reported the usage: it prices
    /// `gateway_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_call: Option<ModelCall>,
    /// The review's call, when its provider reported the usage: it prices
    /// `review_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_call: Option<ModelCall>,
    /// The agent's calls that a fallback profile's model answered, one entry
    /// per model. Their tokens are in the totals above too; they are priced
    /// at their own model, not at `model`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_calls: Vec<FallbackCalls>,
}

/// The agent's calls one fallback model answered, and what they spent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FallbackCalls {
    #[serde(default)]
    pub calls: u32,
    #[serde(flatten)]
    pub spent: ModelCall,
}

/// One model call the system made for an attempt, not its agent: the policy
/// gateway's question or the independent review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCall {
    pub model: String,
    /// Includes the cached and cache-write tokens.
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
}

impl ModelCall {
    /// The call to `model` that spent `usage`, when its provider reported
    /// it.
    ///
    /// WHY not an estimate: a missing count would be priced as nothing
    /// spent; the call's tokens stay unpriced instead.
    ///
    /// A call a fallback profile answered is the call to that profile's
    /// model.
    pub fn reported(model: &str, usage: &LlmUsage) -> Option<Self> {
        let model = usage.fallback_model.as_deref().unwrap_or(model);
        (usage.status == LlmUsageStatus::Exact && !model.is_empty()).then(|| {
            let mut call = Self {
                model: model.to_owned(),
                ..Self::default()
            };
            call.add(usage);
            call
        })
    }

    /// Both calls' tokens, under this call's model.
    fn plus(mut self, other: &ModelCall) -> Self {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(other.cached_input_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self
    }

    /// Add `usage`'s tokens to this call's.
    fn add(&mut self, usage: &LlmUsage) {
        let add = |total: &mut u64, tokens: Option<u64>| {
            *total = total.saturating_add(tokens.unwrap_or_default());
        };
        add(&mut self.input_tokens, usage.input_tokens);
        add(&mut self.output_tokens, usage.output_tokens);
        add(&mut self.cached_input_tokens, usage.cached_input_tokens);
        add(&mut self.cache_write_tokens, usage.cache_write_tokens);
        add(&mut self.reasoning_tokens, usage.reasoning_tokens);
    }
}

impl AttemptUsage {
    /// Add one model call that went to `model`, or to the fallback model
    /// `usage` names.
    pub fn add_call(&mut self, model: &str, usage: &LlmUsage, tool_calls: usize) {
        if self.model.is_none() && !model.is_empty() {
            self.model = Some(model.to_owned());
        }
        if let Some(fallback) = usage.fallback_model.as_deref() {
            let index = match self
                .fallback_calls
                .iter()
                .position(|calls| calls.spent.model == fallback)
            {
                Some(index) => index,
                None => {
                    self.fallback_calls.push(FallbackCalls {
                        calls: 0,
                        spent: ModelCall {
                            model: fallback.to_owned(),
                            ..ModelCall::default()
                        },
                    });
                    self.fallback_calls.len() - 1
                }
            };
            let calls = &mut self.fallback_calls[index];
            calls.calls = calls.calls.saturating_add(1);
            calls.spent.add(usage);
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

/// One model's prices in USD per million tokens. Cached and cache-write
/// input cost the input price unless they have their own.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cached_input: Option<f64>,
    #[serde(default)]
    pub cache_write: Option<f64>,
}

impl ModelPrice {
    /// Whether every price is a finite amount of at least zero.
    pub fn is_valid(&self) -> bool {
        [
            Some(self.input),
            Some(self.output),
            self.cached_input,
            self.cache_write,
        ]
        .into_iter()
        .flatten()
        .all(|price| price.is_finite() && price >= 0.0)
    }
}

/// The prices usage is costed at, as of a date the user states.
///
/// WHY from the user's config: vendor prices change, and the daemon must not
/// claim a price it cannot know (`docs/operations/model-router.md`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PriceTable {
    /// When the prices were taken, as the user wrote it.
    pub as_of: Option<String>,
    /// Prices by model name, as `task status` names the model.
    pub models: std::collections::BTreeMap<String, ModelPrice>,
}

/// What some usage cost: the priced part, and the tokens no price covered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cost {
    /// Millionths of a US dollar.
    pub micro_usd: u64,
    /// Tokens left out of `micro_usd`: calls to a model the table does not
    /// price, and the gateway's and review's when their provider reported
    /// no usage.
    pub unpriced_tokens: u64,
}

impl Cost {
    /// Both costs together.
    pub fn plus(self, other: Self) -> Self {
        Self {
            micro_usd: self.micro_usd.saturating_add(other.micro_usd),
            unpriced_tokens: self.unpriced_tokens.saturating_add(other.unpriced_tokens),
        }
    }
}

impl PriceTable {
    /// Whether no model has a price.
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// What `usage` cost at these prices.
    ///
    /// Reasoning tokens are billed as output: the providers that report them
    /// apart (Gemini thoughts, OpenAI reasoning) charge the output price.
    pub fn cost(&self, usage: &AttemptUsage) -> Cost {
        let answered_by_fallback = usage
            .fallback_calls
            .iter()
            .fold(ModelCall::default(), |sum, calls| sum.plus(&calls.spent));
        let agent = self.call_cost(
            usage.model.as_deref(),
            usage
                .input_tokens
                .saturating_sub(answered_by_fallback.input_tokens),
            usage
                .cached_input_tokens
                .saturating_sub(answered_by_fallback.cached_input_tokens),
            usage
                .cache_write_tokens
                .saturating_sub(answered_by_fallback.cache_write_tokens),
            usage
                .output_tokens
                .saturating_add(usage.reasoning_tokens)
                .saturating_sub(
                    answered_by_fallback
                        .output_tokens
                        .saturating_add(answered_by_fallback.reasoning_tokens),
                ),
        );
        let fallback = usage.fallback_calls.iter().fold(agent, |total, calls| {
            total.plus(self.model_call_cost(&calls.spent))
        });
        [
            (usage.gateway_tokens, &usage.gateway_call),
            (usage.review_tokens, &usage.review_call),
        ]
        .into_iter()
        .fold(fallback, |total, (tokens, call)| {
            total.plus(match call {
                Some(call) => self.model_call_cost(call),
                None => Cost {
                    micro_usd: 0,
                    unpriced_tokens: tokens,
                },
            })
        })
    }

    fn model_call_cost(&self, call: &ModelCall) -> Cost {
        self.call_cost(
            Some(&call.model),
            call.input_tokens,
            call.cached_input_tokens,
            call.cache_write_tokens,
            call.output_tokens.saturating_add(call.reasoning_tokens),
        )
    }

    /// What calls to `model` cost, or their tokens unpriced when the table
    /// has no price for it.
    fn call_cost(
        &self,
        model: Option<&str>,
        input: u64,
        cached: u64,
        written: u64,
        output: u64,
    ) -> Cost {
        let Some(price) = model.and_then(|model| self.models.get(model)) else {
            return Cost {
                micro_usd: 0,
                unpriced_tokens: input.saturating_add(output),
            };
        };
        let cached = cached.min(input);
        let written = written.min(input - cached);
        let fresh = input - cached - written;
        // A price per million tokens is a price in millionths of a dollar
        // per token.
        let micro = fresh as f64 * price.input
            + cached as f64 * price.cached_input.unwrap_or(price.input)
            + written as f64 * price.cache_write.unwrap_or(price.input)
            + output as f64 * price.output;
        Cost {
            // Saturates (the `as` cast) only past 18 trillion dollars.
            micro_usd: micro.round() as u64,
            unpriced_tokens: 0,
        }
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

    /// Add what the policy gateway spent planning the attempt, and its call
    /// when the provider reported the usage.
    pub fn add_gateway(&self, tokens: u64, call: Option<ModelCall>) {
        let mut usage = self.lock();
        usage.gateway_tokens = usage.gateway_tokens.saturating_add(tokens);
        if call.is_some() {
            usage.gateway_call = call;
        }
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
        tally.add_gateway(300, None);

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
        tally.add_gateway(5, None);
        assert!(!tally.snapshot().is_empty());
    }

    fn table() -> PriceTable {
        PriceTable {
            as_of: Some("2026-11-03".into()),
            models: [(
                "deepseek-chat".to_owned(),
                ModelPrice {
                    input: 0.27,
                    output: 1.10,
                    cached_input: Some(0.07),
                    cache_write: None,
                },
            )]
            .into(),
        }
    }

    #[test]
    fn cached_input_reasoning_and_unpriced_side_calls_are_costed_apart() {
        let usage = AttemptUsage {
            model: Some("deepseek-chat".into()),
            input_tokens: 1_000_000,
            cached_input_tokens: 600_000,
            cache_write_tokens: 100_000,
            output_tokens: 20_000,
            reasoning_tokens: 10_000,
            gateway_tokens: 300,
            review_tokens: 700,
            ..AttemptUsage::default()
        };

        // 300k fresh at 0.27, 600k cached at 0.07, 100k written at the
        // input price, 30k output and reasoning at 1.10.
        assert_eq!(
            table().cost(&usage),
            Cost {
                micro_usd: 81_000 + 42_000 + 27_000 + 33_000,
                unpriced_tokens: 1_000,
            }
        );
    }

    #[test]
    fn a_reported_side_call_is_priced_by_its_own_model() {
        let gateway = ModelCall::reported("deepseek-chat", &exact(2_000, 100, 0));
        assert!(gateway.is_some());
        assert_eq!(
            ModelCall::reported("deepseek-chat", &LlmUsage::estimated(2_000, 100)),
            None,
            "an estimate stays unpriced"
        );
        let usage = AttemptUsage {
            model: Some("deepseek-chat".into()),
            input_tokens: 1_000,
            gateway_tokens: 2_100,
            gateway_call: gateway,
            review_tokens: 900,
            review_call: Some(ModelCall {
                model: "other-model".into(),
                input_tokens: 800,
                output_tokens: 100,
                ..ModelCall::default()
            }),
            ..AttemptUsage::default()
        };

        // Agent: 1_000 × 0.27; gateway: 2_000 × 0.27 + 100 × 1.10; the
        // review's model has no price.
        assert_eq!(
            table().cost(&usage),
            Cost {
                micro_usd: 270 + 540 + 110,
                unpriced_tokens: 900,
            }
        );
    }

    #[test]
    fn calls_a_fallback_answered_are_priced_at_the_fallback_model() {
        let mut prices = table();
        prices.models.insert(
            "backup-model".into(),
            ModelPrice {
                input: 1.0,
                output: 2.0,
                cached_input: None,
                cache_write: None,
            },
        );
        let fallback = |input, output| LlmUsage {
            fallback_model: Some("backup-model".into()),
            ..exact(input, output, 0)
        };
        let tally = UsageTally::default();
        tally.add_call("deepseek-chat", &exact(1_000, 100, 0), 0);
        tally.add_call("deepseek-chat", &fallback(2_000, 200), 1);
        tally.add_call("deepseek-chat", &fallback(3_000, 300), 0);

        let usage = tally.snapshot();
        assert_eq!(usage.model.as_deref(), Some("deepseek-chat"));
        assert_eq!(usage.model_calls, 3, "every call counts in the totals");
        assert_eq!(usage.input_tokens, 6_000);
        assert_eq!(
            usage.fallback_calls,
            vec![FallbackCalls {
                calls: 2,
                spent: ModelCall {
                    model: "backup-model".into(),
                    input_tokens: 5_000,
                    output_tokens: 500,
                    ..ModelCall::default()
                },
            }]
        );
        let stored = serde_json::to_value(&usage).unwrap();
        assert_eq!(
            stored["fallback_calls"],
            serde_json::json!([{"calls": 2, "model": "backup-model", "input_tokens": 5_000,
                "output_tokens": 500, "cached_input_tokens": 0, "cache_write_tokens": 0,
                "reasoning_tokens": 0}]),
            "the stored usage record's shape"
        );
        assert_eq!(
            serde_json::from_value::<AttemptUsage>(stored).unwrap(),
            usage
        );
        // Own model: 1_000 × 0.27 + 100 × 1.10; fallback: 5_000 × 1.0 +
        // 500 × 2.0.
        assert_eq!(
            prices.cost(&usage),
            Cost {
                micro_usd: 270 + 110 + 5_000 + 1_000,
                unpriced_tokens: 0,
            }
        );
        assert_eq!(
            ModelCall::reported("deepseek-chat", &fallback(10, 1)).map(|call| call.model),
            Some("backup-model".into()),
            "a side call a fallback answered is that model's call"
        );
    }

    #[test]
    fn a_model_without_a_price_is_unpriced_not_free() {
        let usage = AttemptUsage {
            model: Some("gpt-unknown".into()),
            input_tokens: 500,
            output_tokens: 20,
            gateway_tokens: 5,
            ..AttemptUsage::default()
        };
        assert_eq!(
            table().cost(&usage),
            Cost {
                micro_usd: 0,
                unpriced_tokens: 525,
            }
        );
        assert!(
            !ModelPrice {
                input: -1.0,
                output: 1.0,
                cached_input: None,
                cache_write: None,
            }
            .is_valid()
        );
        assert!(table().models["deepseek-chat"].is_valid());
    }

    #[test]
    fn a_record_without_newer_fields_reads() {
        let usage: AttemptUsage = serde_json::from_str(r#"{"model_calls":2}"#).unwrap();
        assert_eq!(usage.model_calls, 2);
        assert_eq!(usage.first_call_input_tokens, None);
    }
}
