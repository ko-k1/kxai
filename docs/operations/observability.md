---
title: Observability
tags: [observability, tracing, metrics, logging, monitoring]
related: [../core/event-system.md, ../core/workflow.md, ../operations/model-router.md, ../core/scheduler.md]
glossary: [Observability, Tracing, Metrics, Reasoning Log, Structured Logging, Span Tree]
priority: required
reading_order: 6
---

# Observability

Status: **Partial — limited Current telemetry with a Future observability design** as of
2026-07-26. Unless explicitly identified as current, the architecture and
examples below are future requirements.

> **⚠️ Aspirational design document.** The agent tree visualization, reasoning log viewer,
> per-agent metrics aggregation, and distributed tracing described here are **not yet
> implemented**. Current observability is limited to `tracing` INFO/ERROR spans, an SPA
> dashboard with task list, and token_usage/latency_ms on `AIThinkCompleted` events.
> See [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Design Principle

AI systems are non-deterministic black boxes with low reproducibility —
observability is a first-class requirement, not an add-on. The system must
expose: what each agent decided and why, how long it took, what it cost in
tokens, how agents relate, what events led here, and the live dependency
graph.

## Tracing Architecture (Future)

Every meaningful action produces a trace event down the
TaskCreated → TaskScheduled → WorkerSpawned → (ContextAssembled,
SnapshotCreated, AIThink → TokenUsage → AIThinkCompleted, Validation →
AST/TypeCheck/Lint/Security/Test, CommitProposed) → CommitAccepted/Rejected
chain.

```rust
struct TraceSpan { id: SpanId, parent_id: Option<SpanId>, agent_id: AgentId,
    operation: &'static str, started_at: DateTime<Utc>, ended_at: Option<DateTime<Utc>>,
    status: SpanStatus, metadata: HashMap<String, String>,
    tokens_used: Option<u64>, token_cost: Option<f64>, error: Option<String> }
```

Live hierarchy and dashboard views would render the coordinator → lead →
worker tree with per-node status, latency, and token cost, plus a recent-event
feed (`TaskCompleted`, `BuildPassed`, `TaskCreated`, …) and structured per
worker lines (spawn, context assembly, snapshot, think start/complete with
model and tokens, validation gates, commit outcome). For distributed tracing,
each span would carry trace/parent IDs, origin node, and baggage for
OpenTelemetry-compatible export. Staged rollout: structured logging +
in-memory traces → durable trace storage + basic dashboard → OTel export +
distributed viewer.

## Reasoning Log (Future)

Every AI invocation would record reasoning, not just output — span/agent/task
IDs, prompt/completion tokens, latency, reasoning text, decision, and
confidence — enabling post-mortems, training data, cost attribution, and
quality scoring.

## Metrics endpoint

Current. `kotelid` serves `GET /metrics` on its loopback HTTP port in the
Prometheus text exposition format 0.0.4. Like the rest of the HTTP API it needs
the daemon's client token: a scrape sends it as a bearer credential
(`authorization.credentials_file` pointing at
`~/.koteli/auth/<tcp-port>.token`; the token changes on every daemon start).

| Metric | Type | What it is |
|---|---|---|
| `koteli_uptime_seconds` | gauge | Seconds since the daemon started |
| `koteli_events_total` | counter | Events journaled: the next event's cursor |
| `koteli_event_subscribers` | gauge | Open event subscriptions |
| `koteli_tasks{state}` | gauge | Tasks the daemon holds, one sample per task state |
| `koteli_task_model_calls` | gauge | Model calls of every task's attempts |
| `koteli_task_tool_calls` | gauge | Tool calls of every task's attempts |
| `koteli_task_tokens{kind}` | gauge | Tokens by `input` (cached and cache-write included), `output`, `cached_input`, `cache_write`, `reasoning`, `gateway`, `review` |
| `koteli_task_model_calls_by_model{model}` | gauge | Model calls by the model that answered: a fallback profile's calls under its model, the rest under the attempt's |
| `koteli_task_tokens_by_model{model,kind}` | gauge | Tokens by that model and the kinds above; gateway and review under the attempt's model |
| `koteli_task_cost_usd` | gauge | What the tasks cost at the configured prices; absent without prices |
| `koteli_task_unpriced_tokens` | gauge | Tokens no price covered; absent without prices |
| `koteli_chat_model_calls_total{model}` | counter | Model calls chat agent turns made themselves, by the turn's model |
| `koteli_chat_estimated_model_calls_total{model}` | counter | Those whose provider reported no usage, so their tokens are estimates |
| `koteli_chat_tokens_total{model,kind}` | counter | Tokens chat turns spent themselves, by `input` (cached and cache-write included), `output`, `cached_input`, `cache_write`, `reasoning` |
| `koteli_agents{state}` | gauge | Agents in the daemon's graph by `thinking`, `tool_calling`, `completed`, `failed` |
| `koteli_task_queue_seconds` | histogram | From a task's creation to its first dispatch |
| `koteli_task_agent_seconds` | histogram | Each finished attempt's agent run, human waits included |
| `koteli_task_workflow_seconds` | histogram | Each finished attempt's validation, completion gate, and commit |
| `koteli_task_check_seconds{check}` | histogram | Each validation check run that has a duration (in-memory checks have none); a timed-out check counts its limit |
| `koteli_chat_turn_seconds{outcome}` | histogram | Each chat agent turn since the daemon started, by `completed`, `failed`, `interrupted`; waits for a human or a delegated task included |

Task totals are gauges over the tasks the daemon holds, so they include the
finished tasks a previous run recorded and may start above zero. A chat
turn's own provider calls are not in them: the `koteli_chat_*` counters count
those, from the daemon's start and in memory only, so a delegating turn adds
to both families without counting a call twice. `koteli_agents` counts the graph's
at most 256 agents, the oldest dropped first. A call recorded without a
model counts under `model="unknown"`. The histograms share buckets from 0.1 s to 30 min
and, like the task totals, cover the tasks the daemon holds; an attempt
still running is not in them until it ends.

## Metrics Collection (Future)

Per agent: token usage, phased latency, success/failure rate, retry count,
context size, lock wait time. Per task: creation-to-completion time,
validation results, merge/conflict counts, dependency depth. System-wide:
active agents, queue depth, token burn rate, average lifespan, concurrency
level. Sources are the LLM adapter, lifecycle events, task system,
validation pipeline, repository, task graph, and consistency model.

## Related documents

- [Event system](../core/event-system.md)
- [Workflow](../core/workflow.md)
- [Cost-Aware Model Router](../operations/model-router.md)
- [Scheduler](../core/scheduler.md)
