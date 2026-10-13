---
title: Observability
tags: [observability, tracing, metrics, logging, monitoring]
related: [../core/event-system.md, ../core/workflow.md, ../operations/model-router.md, ../core/scheduler.md]
glossary: [Observability, Tracing, Metrics, Reasoning Log, Structured Logging, Span Tree]
priority: required
reading_order: 6
---

# Observability

Status: **Partial: limited Current telemetry with a Future observability design** as of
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
