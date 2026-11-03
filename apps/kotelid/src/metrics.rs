//! The daemon's numbers in the Prometheus text format (`GET /metrics`).
//!
//! WHY written by hand: the format is a few lines of text, and every number
//! comes from the snapshots the JSON API already serves.

use std::fmt::Write;

use koteli_application::daemon::ChatUsage;
use koteli_protocol::{DaemonStatusResult, GraphNodeState, GraphSnapshotResult, TaskSummary};
use koteli_shared::task::TaskState;

/// The content type of the text exposition format.
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Every metric, from one status, task list, graph snapshot, and the chat
/// turns' usage.
///
/// Task totals are gauges over the tasks the daemon holds, finished ones a
/// previous run recorded included, so they may start above zero; a chat
/// turn's own model calls are counted apart, from the daemon's start.
pub fn render(
    status: &DaemonStatusResult,
    tasks: &[TaskSummary],
    graph: &GraphSnapshotResult,
    chat: &ChatUsage,
) -> String {
    let mut out = Metrics::default();
    out.family(
        "koteli_uptime_seconds",
        "gauge",
        "Seconds since the daemon started.",
    );
    out.sample("koteli_uptime_seconds", None, status.uptime_secs);
    out.family(
        "koteli_events_total",
        "counter",
        "Events the daemon journaled: the next event's cursor.",
    );
    out.sample("koteli_events_total", None, status.total_events as u64);
    out.family(
        "koteli_event_subscribers",
        "gauge",
        "Open event subscriptions.",
    );
    out.sample(
        "koteli_event_subscribers",
        None,
        status.subscriber_count as u64,
    );

    out.family("koteli_tasks", "gauge", "Tasks the daemon holds, by state.");
    for state in TaskState::ALL {
        let name = format!("{state:?}");
        let count = tasks.iter().filter(|task| task.state == name).count();
        out.sample(
            "koteli_tasks",
            Some(("state", &snake_case(&name))),
            count as u64,
        );
    }

    let mut usage = Totals::default();
    let mut cost = None::<(u64, u64)>;
    for timing in tasks.iter().filter_map(|task| task.timing.as_ref()) {
        for attempt in &timing.attempts {
            if let Some(spent) = &attempt.usage {
                usage.model_calls += u64::from(spent.model_calls);
                usage.tool_calls += u64::from(spent.tool_calls);
                usage.tokens[0] += spent.input_tokens;
                usage.tokens[1] += spent.output_tokens;
                usage.tokens[2] += spent.cached_input_tokens;
                usage.tokens[3] += spent.cache_write_tokens;
                usage.tokens[4] += spent.reasoning_tokens;
                usage.tokens[5] += spent.gateway_tokens;
                usage.tokens[6] += spent.review_tokens;
            }
        }
        if let Some(spent) = timing.cost {
            let (micro_usd, unpriced) = cost.get_or_insert((0, 0));
            *micro_usd += spent.micro_usd;
            *unpriced += spent.unpriced_tokens;
        }
    }
    out.family(
        "koteli_task_model_calls",
        "gauge",
        "Model calls the agents of the daemon's tasks made.",
    );
    out.sample("koteli_task_model_calls", None, usage.model_calls);
    out.family(
        "koteli_task_tool_calls",
        "gauge",
        "Tool calls the agents of the daemon's tasks made.",
    );
    out.sample("koteli_task_tool_calls", None, usage.tool_calls);
    out.family(
        "koteli_task_tokens",
        "gauge",
        "Tokens the daemon's tasks spent, by kind; input includes cached_input and cache_write.",
    );
    for (kind, tokens) in TOKEN_KINDS.iter().zip(usage.tokens) {
        out.sample("koteli_task_tokens", Some(("kind", kind)), tokens);
    }
    // WHY only with a cost: without prices, zero dollars would read as free.
    if let Some((micro_usd, unpriced)) = cost {
        out.family(
            "koteli_task_cost_usd",
            "gauge",
            "What the daemon's tasks cost at the configured prices, in US dollars.",
        );
        let _ = writeln!(
            out.0,
            "koteli_task_cost_usd {}.{:06}",
            micro_usd / 1_000_000,
            micro_usd % 1_000_000
        );
        out.family(
            "koteli_task_unpriced_tokens",
            "gauge",
            "Tokens of the daemon's tasks no configured price covered.",
        );
        out.sample("koteli_task_unpriced_tokens", None, unpriced);
    }

    out.family(
        "koteli_chat_model_calls_total",
        "counter",
        "Model calls chat turns made themselves, since the daemon started.",
    );
    out.sample("koteli_chat_model_calls_total", None, chat.model_calls);
    out.family(
        "koteli_chat_estimated_model_calls_total",
        "counter",
        "Chat model calls whose provider reported no usage, so their tokens are estimates.",
    );
    out.sample(
        "koteli_chat_estimated_model_calls_total",
        None,
        chat.estimated_calls,
    );
    out.family(
        "koteli_chat_tokens_total",
        "counter",
        "Tokens chat turns spent themselves, by kind; input includes cached_input and cache_write.",
    );
    for (kind, tokens) in [
        ("input", chat.input_tokens),
        ("output", chat.output_tokens),
        ("cached_input", chat.cached_input_tokens),
        ("cache_write", chat.cache_write_tokens),
        ("reasoning", chat.reasoning_tokens),
    ] {
        out.sample("koteli_chat_tokens_total", Some(("kind", kind)), tokens);
    }

    out.family(
        "koteli_agents",
        "gauge",
        "Agents in the daemon's graph (at most 256, the oldest dropped first), by state.",
    );
    for (state, label) in AGENT_STATES {
        let count = graph
            .nodes
            .iter()
            .filter(|node| node.state == state)
            .count();
        out.sample("koteli_agents", Some(("state", label)), count as u64);
    }
    out.0
}

const TOKEN_KINDS: [&str; 7] = [
    "input",
    "output",
    "cached_input",
    "cache_write",
    "reasoning",
    "gateway",
    "review",
];

const AGENT_STATES: [(GraphNodeState, &str); 4] = [
    (GraphNodeState::Thinking, "thinking"),
    (GraphNodeState::ToolCalling, "tool_calling"),
    (GraphNodeState::Completed, "completed"),
    (GraphNodeState::Failed, "failed"),
];

#[derive(Default)]
struct Totals {
    model_calls: u64,
    tool_calls: u64,
    /// In the order of [`TOKEN_KINDS`].
    tokens: [u64; 7],
}

#[derive(Default)]
struct Metrics(String);

impl Metrics {
    fn family(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
    }

    /// WHY no label escaping: every label value is one of this module's
    /// constants.
    fn sample(&mut self, name: &str, label: Option<(&str, &str)>, value: u64) {
        let _ = match label {
            Some((key, label)) => writeln!(self.0, "{name}{{{key}=\"{label}\"}} {value}"),
            None => writeln!(self.0, "{name} {value}"),
        };
    }
}

/// `RetryExhausted` → `retry_exhausted`.
fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (at, character) in name.char_indices() {
        if character.is_ascii_uppercase() {
            if at > 0 {
                out.push('_');
            }
            out.push(character.to_ascii_lowercase());
        } else {
            out.push(character);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{TaskAttempt, TaskCost, TaskTiming, TaskUsage};

    use super::*;

    fn task(state: &str, attempts: Vec<TaskAttempt>, cost: Option<TaskCost>) -> TaskSummary {
        TaskSummary {
            id: "t".into(),
            description: "d".into(),
            kind: "code".into(),
            state: state.into(),
            created_at: "now".into(),
            session: None,
            parent_id: None,
            risk: None,
            verification: None,
            checks: Vec::new(),
            plan: None,
            timing: Some(TaskTiming {
                attempts,
                cost,
                ..TaskTiming::default()
            }),
        }
    }

    fn attempt(calls: u32, input: u64, output: u64) -> TaskAttempt {
        TaskAttempt {
            outcome: "committed".into(),
            usage: Some(TaskUsage {
                model_calls: calls,
                tool_calls: 2,
                input_tokens: input,
                output_tokens: output,
                cached_input_tokens: 10,
                review_tokens: 7,
                ..TaskUsage::default()
            }),
            ..TaskAttempt::default()
        }
    }

    fn status() -> DaemonStatusResult {
        serde_json::from_value(serde_json::json!({
            "running_tasks": 1,
            "queued_tasks": 0,
            "total_events": 42,
            "uptime_secs": 9,
            "subscriber_count": 2
        }))
        .unwrap()
    }

    fn graph(states: &[GraphNodeState]) -> GraphSnapshotResult {
        let nodes: Vec<serde_json::Value> = states
            .iter()
            .enumerate()
            .map(|(at, state)| {
                serde_json::json!({
                    "id": at.to_string(),
                    "label": "worker",
                    "title": "t",
                    "task_id": "t",
                    "state": state,
                    "control": "running",
                    "steerable": true,
                    "metrics": {"model_calls": 0, "tokens": 0, "estimated": false}
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "next_cursor": 0,
            "complete": true,
            "sessions": [],
            "nodes": nodes
        }))
        .unwrap()
    }

    fn line<'a>(text: &'a str, sample: &str) -> &'a str {
        text.lines()
            .find(|line| line.starts_with(&format!("{sample} ")))
            .unwrap_or_else(|| panic!("no {sample} in\n{text}"))
    }

    #[test]
    fn tasks_are_counted_by_state_and_their_usage_summed() {
        let tasks = [
            task(
                "Merged",
                vec![attempt(3, 100, 20), attempt(1, 50, 5)],
                Some(TaskCost {
                    micro_usd: 1_250_000,
                    unpriced_tokens: 7,
                }),
            ),
            task("RetryExhausted", vec![attempt(2, 30, 1)], None),
            task("Running", Vec::new(), None),
        ];
        let text = render(
            &status(),
            &tasks,
            &graph(&[GraphNodeState::Thinking, GraphNodeState::Completed]),
            &ChatUsage::default(),
        );

        assert_eq!(
            line(&text, "koteli_uptime_seconds"),
            "koteli_uptime_seconds 9"
        );
        assert_eq!(line(&text, "koteli_events_total"), "koteli_events_total 42");
        assert_eq!(
            line(&text, "koteli_event_subscribers"),
            "koteli_event_subscribers 2"
        );
        assert_eq!(
            line(&text, r#"koteli_tasks{state="merged"}"#),
            r#"koteli_tasks{state="merged"} 1"#
        );
        assert_eq!(
            line(&text, r#"koteli_tasks{state="retry_exhausted"}"#),
            r#"koteli_tasks{state="retry_exhausted"} 1"#
        );
        assert_eq!(
            line(&text, r#"koteli_tasks{state="pending"}"#),
            r#"koteli_tasks{state="pending"} 0"#
        );
        assert_eq!(
            line(&text, "koteli_task_model_calls"),
            "koteli_task_model_calls 6"
        );
        assert_eq!(
            line(&text, "koteli_task_tool_calls"),
            "koteli_task_tool_calls 6"
        );
        assert_eq!(
            line(&text, r#"koteli_task_tokens{kind="input"}"#),
            r#"koteli_task_tokens{kind="input"} 180"#
        );
        assert_eq!(
            line(&text, r#"koteli_task_tokens{kind="cached_input"}"#),
            r#"koteli_task_tokens{kind="cached_input"} 30"#
        );
        assert_eq!(
            line(&text, r#"koteli_task_tokens{kind="review"}"#),
            r#"koteli_task_tokens{kind="review"} 21"#
        );
        assert_eq!(
            line(&text, "koteli_task_cost_usd"),
            "koteli_task_cost_usd 1.250000"
        );
        assert_eq!(
            line(&text, "koteli_task_unpriced_tokens"),
            "koteli_task_unpriced_tokens 7"
        );
        assert_eq!(
            line(&text, r#"koteli_agents{state="thinking"}"#),
            r#"koteli_agents{state="thinking"} 1"#
        );
        assert_eq!(
            line(&text, r#"koteli_agents{state="tool_calling"}"#),
            r#"koteli_agents{state="tool_calling"} 0"#
        );
    }

    #[test]
    fn without_prices_no_cost_is_shown() {
        let text = render(
            &status(),
            &[task("Merged", vec![attempt(1, 1, 1)], None)],
            &graph(&[]),
            &ChatUsage::default(),
        );
        assert!(!text.contains("koteli_task_cost_usd"), "{text}");
        assert!(!text.contains("koteli_task_unpriced_tokens"), "{text}");
    }

    #[test]
    fn every_family_is_declared_once_before_its_samples() {
        let text = render(&status(), &[], &graph(&[]), &ChatUsage::default());
        let mut declared = std::collections::BTreeSet::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("# TYPE ") {
                let name = rest.split(' ').next().unwrap();
                assert!(declared.insert(name.to_owned()), "{name} declared twice");
            } else if !line.starts_with("# HELP ") {
                let name = line.split(['{', ' ']).next().unwrap();
                assert!(declared.contains(name), "{name} has no TYPE before it");
            }
        }
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn chat_turns_are_counted_apart_from_tasks() {
        let chat = ChatUsage {
            model_calls: 3,
            estimated_calls: 1,
            input_tokens: 900,
            output_tokens: 80,
            cached_input_tokens: 600,
            cache_write_tokens: 0,
            reasoning_tokens: 12,
        };
        let text = render(&status(), &[], &graph(&[]), &chat);

        assert!(
            text.contains("# TYPE koteli_chat_tokens_total counter"),
            "{text}"
        );
        assert_eq!(
            line(&text, "koteli_chat_model_calls_total"),
            "koteli_chat_model_calls_total 3"
        );
        assert_eq!(
            line(&text, "koteli_chat_estimated_model_calls_total"),
            "koteli_chat_estimated_model_calls_total 1"
        );
        assert_eq!(
            line(&text, r#"koteli_chat_tokens_total{kind="input"}"#),
            r#"koteli_chat_tokens_total{kind="input"} 900"#
        );
        assert_eq!(
            line(&text, r#"koteli_chat_tokens_total{kind="reasoning"}"#),
            r#"koteli_chat_tokens_total{kind="reasoning"} 12"#
        );
        assert_eq!(
            line(&text, "koteli_task_model_calls"),
            "koteli_task_model_calls 0"
        );
    }

    #[test]
    fn task_state_labels_are_snake_case() {
        assert_eq!(snake_case("RetryExhausted"), "retry_exhausted");
        assert_eq!(snake_case("Merged"), "merged");
    }
}
