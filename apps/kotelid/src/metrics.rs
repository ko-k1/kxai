//! The daemon's numbers in the Prometheus text format (`GET /metrics`).
//!
//! WHY written by hand: the format is a few lines of text, and every number
//! comes from the snapshots the JSON API already serves.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use koteli_application::daemon::{ChatUsage, DURATION_BUCKETS_MS, DurationHistogram};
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
    chat: &BTreeMap<String, ChatUsage>,
    chat_turns: &BTreeMap<&str, DurationHistogram>,
) -> String {
    let mut out = Metrics::default();
    status_metrics(&mut out, status);
    task_states(&mut out, tasks);
    task_usage(&mut out, tasks);
    chat_usage(&mut out, chat);
    agent_states(&mut out, graph);
    durations(&mut out, tasks);
    out.family(
        "koteli_chat_turn_seconds",
        "histogram",
        "Chat agent turns since the daemon started, by how they ended; waits for a human or a delegated task included.",
    );
    for (outcome, histogram) in chat_turns {
        out.histogram(
            "koteli_chat_turn_seconds",
            Some(("outcome", outcome)),
            histogram,
        );
    }
    out.0
}

fn status_metrics(out: &mut Metrics, status: &DaemonStatusResult) {
    out.family(
        "koteli_uptime_seconds",
        "gauge",
        "Seconds since the daemon started.",
    );
    out.sample("koteli_uptime_seconds", &[], status.uptime_secs);
    out.family(
        "koteli_events_total",
        "counter",
        "Events the daemon journaled: the next event's cursor.",
    );
    out.sample("koteli_events_total", &[], status.total_events as u64);
    out.family(
        "koteli_event_subscribers",
        "gauge",
        "Open event subscriptions.",
    );
    out.sample(
        "koteli_event_subscribers",
        &[],
        status.subscriber_count as u64,
    );
}

/// How many tasks are in each state, every state listed.
///
/// WHY counted in one pass: a scrape used to walk every task once per state.
fn task_states(out: &mut Metrics, tasks: &[TaskSummary]) {
    let mut counts: HashMap<&str, u64> = HashMap::new();
    for task in tasks {
        *counts.entry(task.state.as_str()).or_default() += 1;
    }
    out.family("koteli_tasks", "gauge", "Tasks the daemon holds, by state.");
    for state in TaskState::ALL {
        let name = format!("{state:?}");
        let count = counts.get(name.as_str()).copied().unwrap_or(0);
        out.sample("koteli_tasks", &[("state", &snake_case(&name))], count);
    }
}

/// What the agents of the daemon's tasks spent, in total and by the model
/// that answered, and what it cost when prices are configured.
fn task_usage(out: &mut Metrics, tasks: &[TaskSummary]) {
    let mut usage = Totals::default();
    let mut by_model: BTreeMap<&str, Totals> = BTreeMap::new();
    let mut cost = None::<(u64, u64)>;
    for timing in tasks.iter().filter_map(|task| task.timing.as_ref()) {
        for spent in timing
            .attempts
            .iter()
            .filter_map(|attempt| attempt.usage.as_ref())
        {
            let mut own = Totals::default();
            own.add(spent);
            for fallback in &spent.fallback_calls {
                let answered = Totals::of_fallback(fallback);
                own.take(&answered);
                by_model
                    .entry(fallback.model.as_str())
                    .or_default()
                    .merge(&answered);
            }
            by_model
                .entry(spent.model.as_deref().unwrap_or_default())
                .or_default()
                .merge(&own);
            usage.add(spent);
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
    out.sample("koteli_task_model_calls", &[], usage.model_calls);
    out.family(
        "koteli_task_tool_calls",
        "gauge",
        "Tool calls the agents of the daemon's tasks made.",
    );
    out.sample("koteli_task_tool_calls", &[], usage.tool_calls);
    out.family(
        "koteli_task_tokens",
        "gauge",
        "Tokens the daemon's tasks spent, by kind; input includes cached_input and cache_write.",
    );
    for (kind, tokens) in TOKEN_KINDS.iter().zip(usage.tokens) {
        out.sample("koteli_task_tokens", &[("kind", kind)], tokens);
    }
    out.family(
        "koteli_task_model_calls_by_model",
        "gauge",
        "Model calls the agents of the daemon's tasks made, by the model that answered.",
    );
    for (model, totals) in &by_model {
        out.sample(
            "koteli_task_model_calls_by_model",
            &[("model", model_label(model))],
            totals.model_calls,
        );
    }
    out.family(
        "koteli_task_tokens_by_model",
        "gauge",
        "Tokens the daemon's tasks spent, by the model that answered and kind; gateway and review under the attempt's model.",
    );
    for (model, totals) in &by_model {
        for (kind, tokens) in TOKEN_KINDS.iter().zip(totals.tokens) {
            out.sample(
                "koteli_task_tokens_by_model",
                &[("model", model_label(model)), ("kind", kind)],
                tokens,
            );
        }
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
        out.sample("koteli_task_unpriced_tokens", &[], unpriced);
    }
}

/// What chat turns spent themselves since the daemon started, by model.
fn chat_usage(out: &mut Metrics, chat: &BTreeMap<String, ChatUsage>) {
    out.family(
        "koteli_chat_model_calls_total",
        "counter",
        "Model calls chat turns made themselves since the daemon started, by model.",
    );
    for (model, usage) in chat {
        out.sample(
            "koteli_chat_model_calls_total",
            &[("model", model_label(model))],
            usage.model_calls,
        );
    }
    out.family(
        "koteli_chat_estimated_model_calls_total",
        "counter",
        "Chat model calls whose provider reported no usage, so their tokens are estimates, by model.",
    );
    for (model, usage) in chat {
        out.sample(
            "koteli_chat_estimated_model_calls_total",
            &[("model", model_label(model))],
            usage.estimated_calls,
        );
    }
    out.family(
        "koteli_chat_tokens_total",
        "counter",
        "Tokens chat turns spent themselves, by model and kind; input includes cached_input and cache_write.",
    );
    for (model, usage) in chat {
        for (kind, tokens) in [
            ("input", usage.input_tokens),
            ("output", usage.output_tokens),
            ("cached_input", usage.cached_input_tokens),
            ("cache_write", usage.cache_write_tokens),
            ("reasoning", usage.reasoning_tokens),
        ] {
            out.sample(
                "koteli_chat_tokens_total",
                &[("model", model_label(model)), ("kind", kind)],
                tokens,
            );
        }
    }
}

fn agent_states(out: &mut Metrics, graph: &GraphSnapshotResult) {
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
        out.sample("koteli_agents", &[("state", label)], count as u64);
    }
}

/// Each listener's waiting-connection bound: how many connections wait to
/// authenticate now, and how many were closed to make room, labelled by
/// `listener` (`tcp`, `http`, `remote`).
pub fn render_connections(listeners: &[(&str, usize, u64)]) -> String {
    let mut out = Metrics::default();
    out.family(
        "koteli_connections_waiting",
        "gauge",
        "Connections waiting to authenticate, per listener.",
    );
    for &(listener, waiting, _) in listeners {
        out.sample(
            "koteli_connections_waiting",
            &[("listener", listener)],
            waiting as u64,
        );
    }
    out.family(
        "koteli_connections_evicted_total",
        "counter",
        "Waiting connections closed to make room for newer ones, per listener.",
    );
    for &(listener, _, evicted) in listeners {
        out.sample(
            "koteli_connections_evicted_total",
            &[("listener", listener)],
            evicted,
        );
    }
    out.0
}

/// The durable event journal's appends that failed since the daemon
/// started: each one an event neither stored nor broadcast. `None`, a
/// daemon with no durable journal, renders nothing.
pub fn render_journal(failed_appends: Option<u64>) -> String {
    let Some(failed) = failed_appends else {
        return String::new();
    };
    let mut out = Metrics::default();
    out.family(
        "koteli_journal_failed_appends_total",
        "counter",
        "Events the durable journal failed to append, so neither stored nor broadcast.",
    );
    out.sample("koteli_journal_failed_appends_total", &[], failed);
    out.0
}

/// The trace exporter's spans exported and dropped since the daemon
/// started. `None`, a daemon with no OTLP endpoint, renders nothing.
pub fn render_traces(counts: Option<(u64, u64)>) -> String {
    let Some((exported, dropped)) = counts else {
        return String::new();
    };
    let mut out = Metrics::default();
    out.family(
        "koteli_trace_spans_exported_total",
        "counter",
        "Trace spans the OTLP exporter delivered to its collector.",
    );
    out.sample("koteli_trace_spans_exported_total", &[], exported);
    out.family(
        "koteli_trace_spans_dropped_total",
        "counter",
        "Trace spans dropped: refused by the collector, or past the export queue.",
    );
    out.sample("koteli_trace_spans_dropped_total", &[], dropped);
    out.0
}

/// Histograms of where the daemon's tasks spent their time, from the timing
/// each task records; an attempt still running has no agent or workflow
/// time yet and is left out.
fn durations(out: &mut Metrics, tasks: &[TaskSummary]) {
    let mut queue = DurationHistogram::default();
    let mut agent = DurationHistogram::default();
    let mut workflow = DurationHistogram::default();
    let mut checks: BTreeMap<&str, DurationHistogram> = BTreeMap::new();
    for timing in tasks.iter().filter_map(|task| task.timing.as_ref()) {
        if let Some(ms) = timing.queued_ms {
            queue.observe(ms);
        }
        for attempt in &timing.attempts {
            if let Some(ms) = attempt.agent_ms {
                agent.observe(ms);
            }
            if let Some(ms) = attempt.workflow_ms {
                workflow.observe(ms);
            }
            for check in &attempt.checks {
                if let Some(ms) = check.duration_ms {
                    checks.entry(&check.name).or_default().observe(ms);
                }
            }
        }
    }
    for (name, help, histogram) in [
        (
            "koteli_task_queue_seconds",
            "From a task's creation to its first dispatch.",
            &queue,
        ),
        (
            "koteli_task_agent_seconds",
            "A finished attempt's agent run, human waits included.",
            &agent,
        ),
        (
            "koteli_task_workflow_seconds",
            "A finished attempt's validation, completion gate, and commit.",
            &workflow,
        ),
    ] {
        out.family(name, "histogram", help);
        out.histogram(name, None, histogram);
    }
    out.family(
        "koteli_task_check_seconds",
        "histogram",
        "Each validation check run, by check; a timed-out check counts its limit.",
    );
    for (check, histogram) in &checks {
        out.histogram(
            "koteli_task_check_seconds",
            Some(("check", check)),
            histogram,
        );
    }
}

/// `1500` → `1.5`, the seconds the text format expects.
fn seconds(ms: u64) -> String {
    let text = format!("{}.{:03}", ms / 1_000, ms % 1_000);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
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

impl Totals {
    /// What the calls `fallback` names spent, in [`TOKEN_KINDS`] order.
    fn of_fallback(fallback: &koteli_protocol::TaskFallbackCalls) -> Self {
        Self {
            model_calls: u64::from(fallback.calls),
            tool_calls: 0,
            tokens: [
                fallback.input_tokens,
                fallback.output_tokens,
                fallback.cached_input_tokens,
                fallback.cache_write_tokens,
                fallback.reasoning_tokens,
                0,
                0,
            ],
        }
    }

    fn merge(&mut self, other: &Self) {
        self.model_calls += other.model_calls;
        self.tool_calls += other.tool_calls;
        for (total, tokens) in self.tokens.iter_mut().zip(other.tokens) {
            *total += tokens;
        }
    }

    /// Leave out what `part` counts, which these totals include.
    fn take(&mut self, part: &Self) {
        self.model_calls = self.model_calls.saturating_sub(part.model_calls);
        self.tool_calls = self.tool_calls.saturating_sub(part.tool_calls);
        for (total, tokens) in self.tokens.iter_mut().zip(part.tokens) {
            *total = total.saturating_sub(tokens);
        }
    }

    fn add(&mut self, spent: &koteli_protocol::TaskUsage) {
        self.model_calls += u64::from(spent.model_calls);
        self.tool_calls += u64::from(spent.tool_calls);
        for (total, tokens) in self.tokens.iter_mut().zip([
            spent.input_tokens,
            spent.output_tokens,
            spent.cached_input_tokens,
            spent.cache_write_tokens,
            spent.reasoning_tokens,
            spent.gateway_tokens,
            spent.review_tokens,
        ]) {
            *total += tokens;
        }
    }
}

/// A model as its label shows it; a call recorded without one is `unknown`.
fn model_label(model: &str) -> &str {
    if model.is_empty() { "unknown" } else { model }
}

#[derive(Default)]
struct Metrics(String);

impl Metrics {
    fn family(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
    }

    fn sample(&mut self, name: &str, labels: &[(&str, &str)], value: u64) {
        self.0.push_str(name);
        if !labels.is_empty() {
            self.0.push('{');
            for (at, (key, label)) in labels.iter().enumerate() {
                if at > 0 {
                    self.0.push(',');
                }
                let _ = write!(self.0, "{key}=\"{}\"", escape(label));
            }
            self.0.push('}');
        }
        let _ = writeln!(self.0, " {value}");
    }

    fn histogram(
        &mut self,
        name: &str,
        label: Option<(&str, &str)>,
        histogram: &DurationHistogram,
    ) {
        let labels = label
            .map(|(key, value)| format!("{key}=\"{}\",", escape(value)))
            .unwrap_or_default();
        for (bound, count) in DURATION_BUCKETS_MS.iter().zip(histogram.at_or_below) {
            let _ = writeln!(
                self.0,
                "{name}_bucket{{{labels}le=\"{}\"}} {count}",
                seconds(*bound)
            );
        }
        let _ = writeln!(
            self.0,
            "{name}_bucket{{{labels}le=\"+Inf\"}} {}",
            histogram.count
        );
        let labels = labels.trim_end_matches(',');
        let braces = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{labels}}}")
        };
        let _ = writeln!(
            self.0,
            "{name}_sum{braces} {}\n{name}_count{braces} {}",
            seconds(histogram.sum_ms),
            histogram.count
        );
    }
}

/// A label value as the text format quotes it.
///
/// WHY: check names can come from the project's configuration.
fn escape(value: &str) -> Cow<'_, str> {
    if !value.contains(['\\', '"', '\n']) {
        return Cow::Borrowed(value);
    }
    Cow::Owned(
        value
            .replace('\\', r"\\")
            .replace('"', "\\\"")
            .replace('\n', r"\n"),
    )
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
    use koteli_protocol::{TaskAttempt, TaskCheckRun, TaskCost, TaskTiming, TaskUsage};

    use super::*;

    #[test]
    fn connection_metrics_report_waiting_and_evicted() {
        assert_eq!(
            render_connections(&[("tcp", 3, 41), ("http", 64, 9000)]),
            "# HELP koteli_connections_waiting Connections waiting to authenticate, per listener.\n\
             # TYPE koteli_connections_waiting gauge\n\
             koteli_connections_waiting{listener=\"tcp\"} 3\n\
             koteli_connections_waiting{listener=\"http\"} 64\n\
             # HELP koteli_connections_evicted_total Waiting connections closed to make room for newer ones, per listener.\n\
             # TYPE koteli_connections_evicted_total counter\n\
             koteli_connections_evicted_total{listener=\"tcp\"} 41\n\
             koteli_connections_evicted_total{listener=\"http\"} 9000\n"
        );
    }

    #[test]
    fn journal_failed_appends_are_a_counter_only_with_a_durable_journal() {
        assert_eq!(
            render_journal(Some(3)),
            "# HELP koteli_journal_failed_appends_total Events the durable journal failed to append, so neither stored nor broadcast.\n\
             # TYPE koteli_journal_failed_appends_total counter\n\
             koteli_journal_failed_appends_total 3\n"
        );
        assert!(render_journal(Some(0)).contains("koteli_journal_failed_appends_total 0\n"));
        assert_eq!(render_journal(None), "");
    }

    #[test]
    fn trace_span_counters_show_only_when_an_endpoint_is_configured() {
        let rendered = render_traces(Some((120, 7)));
        assert!(
            rendered.contains("# TYPE koteli_trace_spans_exported_total counter\nkoteli_trace_spans_exported_total 120\n"),
            "{rendered}"
        );
        assert!(
            rendered.contains("# TYPE koteli_trace_spans_dropped_total counter\nkoteli_trace_spans_dropped_total 7\n"),
            "{rendered}"
        );
        assert_eq!(render_traces(None), "");
    }

    fn task(state: &str, attempts: Vec<TaskAttempt>, cost: Option<TaskCost>) -> TaskSummary {
        TaskSummary {
            score: None,
            id: "t".into(),
            description: "d".into(),
            kind: "code".into(),
            state: state.into(),
            created_at: "now".into(),
            session: None,
            parent_id: None,
            handoff: None,
            risk: None,
            verification: None,
            verification_detail: None,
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
            &BTreeMap::new(),
            &BTreeMap::new(),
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
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(!text.contains("koteli_task_cost_usd"), "{text}");
        assert!(!text.contains("koteli_task_unpriced_tokens"), "{text}");
    }

    #[test]
    fn every_family_is_declared_once_before_its_samples() {
        let tasks = [task(
            "Merged",
            vec![timed(1_000, 2_000, &[("Lint", 300)])],
            None,
        )];
        let text = render(
            &status(),
            &tasks,
            &graph(&[]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        let mut declared = std::collections::BTreeMap::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("# TYPE ") {
                let (name, kind) = rest.split_once(' ').unwrap();
                assert!(
                    declared.insert(name.to_owned(), kind.to_owned()).is_none(),
                    "{name} declared twice"
                );
            } else if !line.starts_with("# HELP ") {
                let name = line.split(['{', ' ']).next().unwrap();
                let family = ["_bucket", "_sum", "_count"]
                    .iter()
                    .find_map(|suffix| {
                        let base = name.strip_suffix(suffix)?;
                        (declared.get(base)? == "histogram").then_some(base)
                    })
                    .unwrap_or(name);
                assert!(
                    declared.contains_key(family),
                    "{name} has no TYPE before it"
                );
            }
        }
        assert!(text.ends_with('\n'));
    }

    /// A finished attempt with its agent and workflow time and its checks.
    fn timed(agent_ms: u64, workflow_ms: u64, checks: &[(&str, u64)]) -> TaskAttempt {
        TaskAttempt {
            outcome: "committed".into(),
            agent_ms: Some(agent_ms),
            workflow_ms: Some(workflow_ms),
            checks: checks
                .iter()
                .map(|(name, ms)| TaskCheckRun {
                    name: (*name).into(),
                    status: "passed".into(),
                    duration_ms: Some(*ms),
                    timed_out: false,
                })
                .collect(),
            ..TaskAttempt::default()
        }
    }

    #[test]
    fn durations_fill_cumulative_buckets() {
        let mut queued = task(
            "Merged",
            vec![
                timed(400, 2_500, &[("TypeCheck", 50), ("Lint", 7_000)]),
                timed(90_000, 100, &[("TypeCheck", 1_000)]),
                TaskAttempt {
                    outcome: "running".into(),
                    ..TaskAttempt::default()
                },
            ],
            None,
        );
        queued.timing.as_mut().unwrap().queued_ms = Some(1_500);
        let text = render(
            &status(),
            &[queued],
            &graph(&[]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );

        assert!(
            text.contains("# TYPE koteli_task_agent_seconds histogram"),
            "{text}"
        );
        for (sample, value) in [
            (r#"koteli_task_queue_seconds_bucket{le="1"}"#, "0"),
            (r#"koteli_task_queue_seconds_bucket{le="5"}"#, "1"),
            ("koteli_task_queue_seconds_sum", "1.5"),
            (r#"koteli_task_agent_seconds_bucket{le="0.5"}"#, "1"),
            (r#"koteli_task_agent_seconds_bucket{le="60"}"#, "1"),
            (r#"koteli_task_agent_seconds_bucket{le="120"}"#, "2"),
            (r#"koteli_task_agent_seconds_bucket{le="+Inf"}"#, "2"),
            ("koteli_task_agent_seconds_sum", "90.4"),
            ("koteli_task_agent_seconds_count", "2"),
            ("koteli_task_workflow_seconds_count", "2"),
            (
                r#"koteli_task_check_seconds_bucket{check="TypeCheck",le="0.1"}"#,
                "1",
            ),
            (
                r#"koteli_task_check_seconds_bucket{check="TypeCheck",le="1"}"#,
                "2",
            ),
            (r#"koteli_task_check_seconds_count{check="TypeCheck"}"#, "2"),
            (r#"koteli_task_check_seconds_sum{check="Lint"}"#, "7"),
            (
                r#"koteli_task_check_seconds_bucket{check="Lint",le="5"}"#,
                "0",
            ),
            (
                r#"koteli_task_check_seconds_bucket{check="Lint",le="1800"}"#,
                "1",
            ),
        ] {
            assert_eq!(line(&text, sample), format!("{sample} {value}"));
        }
    }

    #[test]
    fn label_values_are_escaped() {
        let tasks = [task(
            "Merged",
            vec![timed(1, 1, &[("say \"hi\"\\\n", 1)])],
            None,
        )];
        let text = render(
            &status(),
            &tasks,
            &graph(&[]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(
            text.contains(r#"koteli_task_check_seconds_count{check="say \"hi\"\\\n"} 1"#),
            "{text}"
        );
    }

    #[test]
    fn chat_turns_are_timed_by_outcome() {
        let mut completed = DurationHistogram::default();
        completed.observe(2_000);
        completed.observe(45_000);
        let turns = BTreeMap::from([("completed", completed)]);
        let text = render(&status(), &[], &graph(&[]), &BTreeMap::new(), &turns);

        assert!(
            text.contains("# TYPE koteli_chat_turn_seconds histogram"),
            "{text}"
        );
        for (sample, value) in [
            (
                r#"koteli_chat_turn_seconds_bucket{outcome="completed",le="5"}"#,
                "1",
            ),
            (
                r#"koteli_chat_turn_seconds_bucket{outcome="completed",le="60"}"#,
                "2",
            ),
            (r#"koteli_chat_turn_seconds_sum{outcome="completed"}"#, "47"),
            (
                r#"koteli_chat_turn_seconds_count{outcome="completed"}"#,
                "2",
            ),
        ] {
            assert_eq!(line(&text, sample), format!("{sample} {value}"));
        }
    }

    #[test]
    fn seconds_drop_trailing_zeros() {
        assert_eq!(seconds(0), "0");
        assert_eq!(seconds(100), "0.1");
        assert_eq!(seconds(1_800_000), "1800");
        assert_eq!(seconds(90_400), "90.4");
        assert_eq!(seconds(1_234), "1.234");
    }

    #[test]
    fn chat_turns_are_counted_apart_from_tasks_by_model() {
        let chat = BTreeMap::from([
            (
                "big".to_owned(),
                ChatUsage {
                    model_calls: 3,
                    estimated_calls: 1,
                    input_tokens: 900,
                    output_tokens: 80,
                    cached_input_tokens: 600,
                    cache_write_tokens: 0,
                    reasoning_tokens: 12,
                },
            ),
            (
                String::new(),
                ChatUsage {
                    model_calls: 1,
                    ..ChatUsage::default()
                },
            ),
        ]);
        let text = render(&status(), &[], &graph(&[]), &chat, &BTreeMap::new());

        assert!(
            text.contains("# TYPE koteli_chat_tokens_total counter"),
            "{text}"
        );
        for (sample, value) in [
            (r#"koteli_chat_model_calls_total{model="big"}"#, "3"),
            (r#"koteli_chat_model_calls_total{model="unknown"}"#, "1"),
            (
                r#"koteli_chat_estimated_model_calls_total{model="big"}"#,
                "1",
            ),
            (
                r#"koteli_chat_tokens_total{model="big",kind="input"}"#,
                "900",
            ),
            (
                r#"koteli_chat_tokens_total{model="big",kind="reasoning"}"#,
                "12",
            ),
            ("koteli_task_model_calls", "0"),
        ] {
            assert_eq!(line(&text, sample), format!("{sample} {value}"));
        }
    }

    #[test]
    fn task_usage_is_split_by_the_attempts_model() {
        let with_model = |model: Option<&str>, calls: u32, input: u64| TaskAttempt {
            usage: Some(TaskUsage {
                model: model.map(str::to_owned),
                model_calls: calls,
                input_tokens: input,
                ..TaskUsage::default()
            }),
            ..attempt(0, 0, 0)
        };
        let tasks = [
            task(
                "Merged",
                vec![
                    with_model(Some("big"), 2, 100),
                    with_model(Some("small"), 1, 10),
                ],
                None,
            ),
            task(
                "Failed",
                vec![with_model(Some("big"), 1, 50), with_model(None, 0, 0)],
                None,
            ),
        ];
        let text = render(
            &status(),
            &tasks,
            &graph(&[]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );

        for (sample, value) in [
            (r#"koteli_task_model_calls_by_model{model="big"}"#, "3"),
            (r#"koteli_task_model_calls_by_model{model="small"}"#, "1"),
            (r#"koteli_task_model_calls_by_model{model="unknown"}"#, "0"),
            (
                r#"koteli_task_tokens_by_model{model="big",kind="input"}"#,
                "150",
            ),
            (
                r#"koteli_task_tokens_by_model{model="small",kind="input"}"#,
                "10",
            ),
            ("koteli_task_model_calls", "4"),
        ] {
            assert_eq!(line(&text, sample), format!("{sample} {value}"));
        }
    }

    #[test]
    fn calls_a_fallback_answered_count_under_its_model() {
        let spent = TaskAttempt {
            usage: Some(TaskUsage {
                model: Some("big".into()),
                model_calls: 5,
                input_tokens: 1_000,
                output_tokens: 100,
                review_tokens: 7,
                fallback_calls: vec![koteli_protocol::TaskFallbackCalls {
                    model: "backup".into(),
                    calls: 3,
                    input_tokens: 600,
                    output_tokens: 40,
                    ..koteli_protocol::TaskFallbackCalls::default()
                }],
                ..TaskUsage::default()
            }),
            ..attempt(0, 0, 0)
        };
        let text = render(
            &status(),
            &[task("Merged", vec![spent], None)],
            &graph(&[]),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );

        for (sample, value) in [
            (r#"koteli_task_model_calls_by_model{model="big"}"#, "2"),
            (r#"koteli_task_model_calls_by_model{model="backup"}"#, "3"),
            (
                r#"koteli_task_tokens_by_model{model="big",kind="input"}"#,
                "400",
            ),
            (
                r#"koteli_task_tokens_by_model{model="backup",kind="output"}"#,
                "40",
            ),
            (
                r#"koteli_task_tokens_by_model{model="big",kind="review"}"#,
                "7",
            ),
            (
                r#"koteli_task_tokens_by_model{model="backup",kind="review"}"#,
                "0",
            ),
            ("koteli_task_model_calls", "5"),
            (r#"koteli_task_tokens{kind="input"}"#, "1000"),
        ] {
            assert_eq!(line(&text, sample), format!("{sample} {value}"));
        }
    }

    #[test]
    fn task_state_labels_are_snake_case() {
        assert_eq!(snake_case("RetryExhausted"), "retry_exhausted");
        assert_eq!(snake_case("Merged"), "merged");
    }
}
