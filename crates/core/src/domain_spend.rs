//! What a domain spent over a window, and whether a new delegation may
//! start in it (I-073 S2, [design]).
//!
//! A domain is capped by what its tasks spent, in tokens or in priced US
//! dollars, over a rolling window: the usage records of finished tasks whose
//! `finished_at` is in the window, plus the attempts running tasks of the
//! domain already finished. A spent domain refuses new delegations; a task
//! already admitted runs to its end under its own budget.
//!
//! [design]: ../../../docs/core/scheduler.md

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};

use crate::execution::UsageRecord;
use crate::usage::{AttemptUsage, PriceTable};

/// The window when none is configured.
pub const DEFAULT_WINDOW_HOURS: u32 = 24;

/// One domain's caps; 0 is no cap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpendLimit {
    pub max_tokens: u64,
    /// Millionths of a US dollar.
    pub max_micro_usd: u64,
}

impl SpendLimit {
    fn is_none(&self) -> bool {
        self.max_tokens == 0 && self.max_micro_usd == 0
    }
}

/// Every domain's caps, one domain's overriding them, and the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendLimits {
    pub every: SpendLimit,
    pub domains: HashMap<String, SpendLimit>,
    pub window_hours: u32,
}

impl Default for SpendLimits {
    fn default() -> Self {
        Self {
            every: SpendLimit::default(),
            domains: HashMap::new(),
            window_hours: DEFAULT_WINDOW_HOURS,
        }
    }
}

impl SpendLimits {
    /// `domain`'s caps: its own when configured, else every domain's.
    pub fn of(&self, domain: &str) -> SpendLimit {
        self.domains.get(domain).copied().unwrap_or(self.every)
    }

    /// Whether any domain is capped at all.
    pub fn any(&self) -> bool {
        !self.every.is_none() || self.domains.values().any(|limit| !limit.is_none())
    }

    fn window(&self) -> Duration {
        Duration::hours(i64::from(self.window_hours.max(1)))
    }
}

/// What a domain spent in the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    pub tokens: u64,
    pub micro_usd: u64,
    /// When the oldest finished spend counted leaves the window.
    pub frees_from: Option<DateTime<Utc>>,
}

/// What `domain` spent in the window ending `now`: the finished `records`
/// that name it, and `running`, the finished attempts of its running tasks.
pub fn spent(
    domain: &str,
    records: &[UsageRecord],
    running: &[AttemptUsage],
    limits: &SpendLimits,
    prices: &PriceTable,
    now: DateTime<Utc>,
) -> Spent {
    let window = limits.window();
    let mut total = Spent::default();
    let mut add = |usage: &AttemptUsage| {
        total.tokens = total.tokens.saturating_add(usage.total_tokens());
        total.micro_usd = total.micro_usd.saturating_add(prices.cost(usage).micro_usd);
    };
    let mut oldest: Option<DateTime<Utc>> = None;
    for record in records.iter().filter(|record| {
        record.domain.as_deref() == Some(domain) && now - record.finished_at < window
    }) {
        for usage in record
            .attempts
            .iter()
            .filter_map(|attempt| attempt.usage.as_ref())
        {
            add(usage);
        }
        oldest = Some(oldest.map_or(record.finished_at, |at| at.min(record.finished_at)));
    }
    running.iter().for_each(&mut add);
    total.frees_from = oldest.map(|at| at + window);
    total
}

/// Why a delegation to `domain` may not start, or `None` when it may.
///
/// WHY at the limit and not only over it: the limit is what the domain may
/// spend, so one that reached it has none left for a new task.
pub fn refusal(domain: &str, spent: &Spent, limits: &SpendLimits) -> Option<String> {
    let limit = limits.of(domain);
    let hours = limits.window_hours.max(1);
    let over = if limit.max_tokens > 0 && spent.tokens >= limit.max_tokens {
        format!("{} of {} tokens", spent.tokens, limit.max_tokens)
    } else if limit.max_micro_usd > 0 && spent.micro_usd >= limit.max_micro_usd {
        format!(
            "{} of {}",
            dollars(spent.micro_usd),
            dollars(limit.max_micro_usd)
        )
    } else {
        return None;
    };
    let frees = spent.frees_from.map_or_else(
        || "as its running tasks' spend ages out".to_owned(),
        |at| format!("from {}", at.format("%Y-%m-%d %H:%M UTC")),
    );
    Some(format!(
        "domain {domain} spent {over} in the last {hours} h; it frees {frees}"
    ))
}

fn dollars(micro_usd: u64) -> String {
    format!("${}.{:06}", micro_usd / 1_000_000, micro_usd % 1_000_000)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution::{USAGE_RECORD_VERSION, UsageAttempt};
    use crate::runtime::AttemptOutcome;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::TaskState;

    fn usage(tokens: u64) -> AttemptUsage {
        AttemptUsage {
            input_tokens: tokens,
            ..AttemptUsage::default()
        }
    }

    fn record(domain: Option<&str>, tokens: u64, finished_at: DateTime<Utc>) -> UsageRecord {
        UsageRecord {
            usage_version: USAGE_RECORD_VERSION,
            task_id: TaskId::new(),
            parent: None,
            session: None,
            kind: "implement".into(),
            state: TaskState::Merged,
            created_at: finished_at,
            finished_at,
            domain: domain.map(Into::into),
            attempts: vec![UsageAttempt {
                outcome: AttemptOutcome::Committed,
                usage: Some(usage(tokens)),
            }],
        }
    }

    fn limits(max_tokens: u64) -> SpendLimits {
        SpendLimits {
            every: SpendLimit {
                max_tokens,
                max_micro_usd: 0,
            },
            ..SpendLimits::default()
        }
    }

    #[test]
    fn a_domain_s_spend_is_its_records_in_the_window_and_its_running_attempts() {
        let now = Utc::now();
        let records = [
            record(Some("crates/auth"), 100, now - Duration::hours(2)),
            record(Some("crates/auth"), 50, now - Duration::hours(30)),
            record(Some("crates/ui"), 70, now - Duration::hours(1)),
            record(None, 90, now - Duration::hours(1)),
        ];
        let spent = spent(
            "crates/auth",
            &records,
            &[usage(5)],
            &limits(0),
            &PriceTable::default(),
            now,
        );
        assert_eq!(
            spent.tokens, 105,
            "the old record, other domains, and unnamed records are left out"
        );
        assert_eq!(
            spent.frees_from,
            Some(now - Duration::hours(2) + Duration::hours(24))
        );
    }

    #[test]
    fn a_domain_at_its_limit_refuses_and_says_when_it_frees() {
        let at = DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z")
            .unwrap()
            .to_utc();
        let spent = Spent {
            tokens: 200,
            micro_usd: 0,
            frees_from: Some(at),
        };
        assert_eq!(
            refusal("crates/auth", &spent, &limits(200)).as_deref(),
            Some(
                "domain crates/auth spent 200 of 200 tokens in the last 24 h; it frees from 2026-11-29 10:00 UTC"
            )
        );
        assert_eq!(
            refusal("crates/auth", &spent, &limits(201)),
            None,
            "below the limit"
        );
        assert_eq!(refusal("crates/auth", &spent, &limits(0)), None, "no limit");

        let dollars = SpendLimits {
            every: SpendLimit {
                max_tokens: 0,
                max_micro_usd: 1_500_000,
            },
            ..SpendLimits::default()
        };
        let costly = Spent {
            tokens: 1,
            micro_usd: 2_000_000,
            frees_from: None,
        };
        assert_eq!(
            refusal("root", &costly, &dollars).as_deref(),
            Some(
                "domain root spent $2 of $1.5 in the last 24 h; it frees as its running tasks' spend ages out"
            )
        );
        let mut own = dollars.clone();
        own.domains.insert("root".into(), SpendLimit::default());
        assert_eq!(
            refusal("root", &costly, &own),
            None,
            "a domain's own setting overrides every domain's"
        );
        assert!(dollars.any());
        assert!(!SpendLimits::default().any());
    }
}
