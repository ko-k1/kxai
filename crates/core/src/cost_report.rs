//! Cost per task over the usage log: the measurement the cost-per-task plan
//! asks for (`.agents/plans/2026-10-30-cost-per-task.md`, §2).
//!
//! A delegation is one task tree: each sub-task's usage rolls up into its
//! root, so a split task counts once.

use std::collections::{BTreeMap, HashMap};

use koteli_shared::id::TaskId;
use serde::Serialize;

use crate::execution::UsageRecord;
use crate::usage::{AttemptUsage, Cost, PriceTable};

/// Every metric of one set of logged tasks.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CostReport {
    /// Root tasks: one per delegation, failed and cancelled ones included.
    pub tasks: usize,
    /// Root tasks whose change merged.
    pub solved: usize,
    /// Sub-tasks rolled up into their roots.
    pub sub_tasks: usize,
    pub model_calls: u64,
    /// Every token, the gateway's and the review's included.
    pub tokens: u64,
    pub tokens_per_solved: Option<u64>,
    /// Cached input over all input of the agents' calls.
    pub cache_hit_rate: Option<f64>,
    /// First-call input over all input: the share the harness re-sends.
    pub fixed_payload_share: Option<f64>,
    /// Money, present only when some price applies.
    pub cost: Option<CostMetrics>,
    /// Tokens no price covered, never counted as free.
    pub unpriced_tokens: u64,
    /// The date the user gave the prices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prices_as_of: Option<String>,
    /// Calls per model, for spotting an unpriced one.
    pub models: BTreeMap<String, u64>,
}

/// Money metrics in millionths of a US dollar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CostMetrics {
    pub total_micro_usd: u64,
    pub mean_micro_usd: u64,
    pub median_micro_usd: u64,
    /// Everything spent, failures included, over the solved tasks.
    pub per_solved_micro_usd: Option<u64>,
}

impl CostReport {
    /// The report of `records` at `prices`.
    pub fn of(records: &[UsageRecord], prices: &PriceTable) -> Self {
        let by_id: HashMap<TaskId, &UsageRecord> = records
            .iter()
            .map(|record| (record.task_id, record))
            .collect();
        // Root id -> (solved, cost).
        let mut roots: HashMap<TaskId, (bool, Cost)> = HashMap::new();
        let mut report = Self {
            prices_as_of: prices.as_of.clone(),
            ..Self::default()
        };
        let (mut input, mut cached, mut first_calls) = (0u64, 0u64, 0u64);
        for record in records {
            let root = root_of(record, &by_id);
            let entry = roots.entry(root).or_default();
            if root == record.task_id {
                entry.0 = record.solved();
            } else {
                report.sub_tasks += 1;
            }
            for usage in record
                .attempts
                .iter()
                .filter_map(|attempt| attempt.usage.as_ref())
            {
                entry.1 = entry.1.plus(prices.cost(usage));
                report.model_calls += u64::from(usage.model_calls);
                report.tokens = report.tokens.saturating_add(usage.total_tokens());
                input = input.saturating_add(usage.input_tokens);
                cached = cached.saturating_add(usage.cached_input_tokens);
                first_calls =
                    first_calls.saturating_add(usage.first_call_input_tokens.unwrap_or_default());
                count_model(&mut report.models, usage);
            }
        }
        report.tasks = roots.len();
        report.solved = roots.values().filter(|(solved, _)| *solved).count();
        let total = roots
            .values()
            .fold(Cost::default(), |total, (_, cost)| total.plus(*cost));
        report.unpriced_tokens = total.unpriced_tokens;
        report.tokens_per_solved = per(report.tokens, report.solved);
        report.cache_hit_rate = ratio(cached, input);
        report.fixed_payload_share = ratio(first_calls, input);
        if !prices.is_empty() && report.tasks > 0 {
            let mut costs: Vec<u64> = roots.values().map(|(_, cost)| cost.micro_usd).collect();
            costs.sort_unstable();
            let middle = costs.len() / 2;
            let median = if costs.len().is_multiple_of(2) {
                // Saturates never: the mean of two u64 values fits a u64.
                ((u128::from(costs[middle - 1]) + u128::from(costs[middle])) / 2) as u64
            } else {
                costs[middle]
            };
            report.cost = Some(CostMetrics {
                total_micro_usd: total.micro_usd,
                mean_micro_usd: total.micro_usd / costs.len() as u64,
                median_micro_usd: median,
                per_solved_micro_usd: per(total.micro_usd, report.solved),
            });
        }
        report
    }
}

/// The root of `record`'s task tree among the logged tasks; a task whose
/// parent is not logged is its own root.
fn root_of(record: &UsageRecord, by_id: &HashMap<TaskId, &UsageRecord>) -> TaskId {
    let mut root = record;
    // WHY bounded: a corrupt log could hold a parent cycle.
    for _ in 0..by_id.len() {
        match root.parent.and_then(|parent| by_id.get(&parent)) {
            Some(parent) => root = parent,
            None => break,
        }
    }
    root.task_id
}

/// Count `usage`'s calls under the model that answered them: a fallback's
/// under its own, the rest under the attempt's.
fn count_model(models: &mut BTreeMap<String, u64>, usage: &AttemptUsage) {
    let mut own = usage.model_calls;
    for fallback in &usage.fallback_calls {
        own = own.saturating_sub(fallback.calls);
        if fallback.calls > 0 {
            *models.entry(fallback.spent.model.clone()).or_default() += u64::from(fallback.calls);
        }
    }
    if own > 0 {
        let model = usage.model.clone().unwrap_or_else(|| "unknown".into());
        *models.entry(model).or_default() += u64::from(own);
    }
}

fn per(total: u64, count: usize) -> Option<u64> {
    (count > 0).then(|| total / count as u64)
}

fn ratio(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then(|| part as f64 / whole as f64)
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_shared::task::TaskState;

    use super::*;
    use crate::execution::{USAGE_RECORD_VERSION, UsageAttempt};
    use crate::runtime::{AttemptOutcome, FailureKind};
    use crate::usage::{FallbackCalls, ModelCall, ModelPrice};

    fn record(state: TaskState, parent: Option<TaskId>, input: u64, cached: u64) -> UsageRecord {
        UsageRecord {
            usage_version: USAGE_RECORD_VERSION,
            task_id: TaskId::new(),
            parent,
            session: None,
            kind: "implement".into(),
            state,
            created_at: Utc::now(),
            finished_at: Utc::now(),
            domain: None,
            attempts: vec![UsageAttempt {
                outcome: if state == TaskState::Merged {
                    AttemptOutcome::Committed
                } else {
                    AttemptOutcome::Failed(FailureKind::Checks)
                },
                usage: Some(AttemptUsage {
                    model: Some("m".into()),
                    model_calls: 2,
                    input_tokens: input,
                    cached_input_tokens: cached,
                    first_call_input_tokens: Some(input / 4),
                    review_tokens: 100,
                    ..AttemptUsage::default()
                }),
            }],
        }
    }

    fn prices() -> PriceTable {
        PriceTable {
            as_of: Some("2026-11-03".into()),
            models: [(
                "m".to_owned(),
                ModelPrice {
                    input: 1.0,
                    output: 1.0,
                    cached_input: Some(0.0),
                    cache_write: None,
                },
            )]
            .into(),
        }
    }

    #[test]
    fn sub_tasks_roll_into_their_root_and_failures_count_toward_each_solved_task() {
        let root = record(TaskState::Merged, None, 1_000, 500);
        let child = record(TaskState::Merged, Some(root.task_id), 3_000, 0);
        let failed = record(TaskState::Failed, None, 2_000, 1_000);

        let report = CostReport::of(&[child, root, failed], &prices());

        assert_eq!((report.tasks, report.solved, report.sub_tasks), (2, 1, 1));
        // Root tree: 500 + 3_000 fresh input; the failed task: 1_000.
        assert_eq!(
            report.cost,
            Some(CostMetrics {
                total_micro_usd: 4_500,
                mean_micro_usd: 2_250,
                median_micro_usd: 2_250,
                per_solved_micro_usd: Some(4_500),
            })
        );
        assert_eq!(report.unpriced_tokens, 300, "the reviews' tokens");
        assert_eq!(report.tokens, 6_300);
        assert_eq!(report.tokens_per_solved, Some(6_300));
        assert_eq!(report.cache_hit_rate, Some(0.25));
        assert_eq!(report.fixed_payload_share, Some(0.25));
        assert_eq!(report.models["m"], 6);
    }

    #[test]
    fn without_prices_or_tasks_no_money_is_claimed() {
        let report = CostReport::of(
            &[record(TaskState::Merged, None, 100, 0)],
            &PriceTable::default(),
        );
        assert_eq!(report.cost, None);
        assert_eq!(report.unpriced_tokens, 200);

        let empty = CostReport::of(&[], &prices());
        assert_eq!((empty.tasks, empty.cost), (0, None));
        assert_eq!(empty.cache_hit_rate, None);
    }

    #[test]
    fn calls_a_fallback_answered_count_under_its_model() {
        let mut task = record(TaskState::Merged, None, 1_000, 0);
        let usage = task.attempts[0].usage.as_mut().unwrap();
        usage.model_calls = 5;
        usage.fallback_calls = vec![FallbackCalls {
            calls: 3,
            spent: ModelCall {
                model: "backup".into(),
                input_tokens: 600,
                ..ModelCall::default()
            },
        }];

        let report = CostReport::of(&[task], &prices());

        assert_eq!(report.models["m"], 2);
        assert_eq!(report.models["backup"], 3);
        // 400 input at `m`'s price; `backup` has none.
        assert_eq!(report.cost.unwrap().total_micro_usd, 400);
        assert_eq!(report.unpriced_tokens, 100 + 600);
    }

    #[test]
    fn a_parent_cycle_does_not_hang() {
        let mut first = record(TaskState::Failed, None, 10, 0);
        let mut second = record(TaskState::Failed, None, 10, 0);
        first.parent = Some(second.task_id);
        second.parent = Some(first.task_id);
        let report = CostReport::of(&[first, second], &prices());
        assert!(report.tasks >= 1);
    }
}
