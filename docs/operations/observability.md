---
title: Observability
tags: [observability, tracing, metrics, logging, monitoring]
related: [../core/event-system.md, ../core/workflow.md, ../operations/model-router.md, ../core/scheduler.md]
glossary: [Observability, Tracing, Metrics, Reasoning Log, Structured Logging, Span Tree]
priority: required
reading_order: 6
---

# Observability

Status: **Limited Current telemetry with a Future observability design** as of
2026-07-26. Unless explicitly identified as current, the architecture and
examples below are future requirements.

> **⚠️ Aspirational design document.** The agent tree visualization, reasoning log viewer,
> per-agent metrics aggregation, and distributed tracing described here are **not yet
> implemented**. Current observability is limited to `tracing` INFO/ERROR spans, an SPA
> dashboard with task list, and token_usage/latency_ms on `AIThinkCompleted` events.
> See [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Design Principle

AI systems are harder to debug than traditional software. They are non-deterministic, reasoning is a black box, reproducibility is low, and failure modes are varied. **Observability is not optional — it is a first-class architectural requirement.**

The system must make visible:
- What each agent decided and why (reasoning trace)
- How long each decision took (latency)
- How many tokens each decision cost (token usage)
- How agents relate to each other (agent tree)
- What events led to the current state (event causality chain)
- What the system's dependency graph looks like at any moment

## Tracing Architecture

Every meaningful action in the system produces a trace event:

```
TaskCreated
  └── TaskScheduled
       └── WorkerSpawned
            ├── ContextAssembled
            ├── SnapshotCreated
            ├── AIThinkStarted
            │    ├── TokenUsage(...)
            │    └── AIThinkCompleted
            ├── ValidationStarted
            │    ├── ASTCheck
            │    ├── TypeCheck
            │    ├── LintCheck
            │    ├── SecurityCheck
            │    └── TestRun
            ├── CommitProposed
            └── CommitAccepted/CommitRejected
```

### Trace Structure

```rust
struct TraceSpan {
    id: SpanId,
    parent_id: Option<SpanId>,
    agent_id: AgentId,
    operation: &'static str,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    status: SpanStatus,
    metadata: HashMap<String, String>,
    // Captured automatically
    tokens_used: Option<u64>,
    token_cost: Option<f64>,
    error: Option<String>,
}
```

### Agent Tree

The runtime maintains the full agent hierarchy in real-time:

```
Root Coordinator
  ├── Backend Lead
  │    ├── Worker #42 (Implement: AuthService OAuth)
  │    │    ├── Status: Committed ✓ (1.2s, 450 tokens)
  │    │    └── Span: AIThink → 320ms, 340 tokens
  │    └── Worker #43 (Review: auth module)
  │         └── Status: Running (0.8s so far)
  ├── Frontend Lead
  │    └── Worker #44 (Update: login form)
  │         └── Status: ValidationFailed ✗
  │              └── Error: typecheck error in LoginForm.tsx:42
  └── Infra Lead
       └── Worker #45 (Deploy: staging)
            └── Status: Queued
```

## Reasoning Log

Every AI invocation records its reasoning, not just its output:

```json
{
    "span_id": "span_abc123",
    "agent_id": "backend-worker-42",
    "task_id": "task_xyz789",
    "prompt_tokens": 1200,
    "completion_tokens": 340,
    "latency_ms": 1250,
    "reasoning": "The AuthService trait needs an OAuth method. I'll add `async fn authenticate_with_oauth(&self, token: &str) -> Result<User>` to the trait and implement it in the PostgresAuth implementation.",
    "decision": "modify_trait:AuthService",
    "confidence": 0.85
}
```

This enables:
- Post-mortem analysis of AI decisions
- Training dataset generation from real usage
- Cost attribution per task/agent/domain
- Quality scoring of AI outputs

## Metrics Collection

### Per-Agent Metrics

| Metric | Source | Purpose |
|--------|--------|---------|
| Token usage (prompt + completion) | LLM adapter | Cost tracking |
| Latency (total + by phase) | Trace spans | Performance monitoring |
| Success/failure rate | Lifecycle events | Quality assessment |
| Retry count | Task system | Reliability analysis |
| Context size | Memory system | Efficiency analysis |
| Lock wait time | Consistency model | Contention detection |

### Per-Task Metrics

| Metric | Source | Purpose |
|--------|--------|---------|
| Time from creation to completion | Task system | Throughput |
| Validation pass/fail | Validation pipeline | Code quality |
| Merge count / conflict count | Repository | Coordination overhead |
| Dependency depth | Task graph | Complexity analysis |

### System-Wide Metrics

| Metric | Purpose |
|--------|---------|
| Active agent count | Resource utilization |
| Queue depth | Backlog pressure |
| Token burn rate | Cost projection |
| Average agent lifespan | Efficiency |
| Concurrency level | Throughput |

## Visualization

### Real-Time Dashboard
```
Active Agents: 3    Queue: 2    Tokens/min: 1,240    Cost/min: $0.03

Agent Tree:
  ├─ Backend Lead ─── Worker #42 ● (AuthService)   0.3s
  ├─ Frontend Lead ── Worker #44 ● (login form)    2.1s
  │                      └── Validation...    0.4s
  └─ Infra Lead ──── Worker #45 ◌ (deploy)        queued

Recent Events:
  10:20:01  TaskCompleted  auth-oauth     ✓  |  1.2s  340tok
  10:19:58  BuildPassed    main                    |  3.4s
  10:19:55  TaskCreated    deploy-staging          |  0.0s
```

### Log Output
```
[10:20:01] [BackendLead] Spawning Worker #42 for task auth-oauth
[10:20:01] [Worker #42] Context assembled (2 files, 3400 tokens)
[10:20:01] [Worker #42] Snapshot created (tempdir: /tmp/kxai/snap_abc)
[10:20:02] [Worker #42] AI Think started (model: claude-sonnet)
[10:20:03] [Worker #42] AI Think completed (1.2s, 340/860 tokens)
[10:20:03] [Worker #42] Validation: AST ✓, TypeCheck ✓, Lint ✓
[10:20:03] [Worker #42] CommitAccepted ✓ (merged: 1 file, +42/-5 lines)
```

## Distributed Tracing (Phase 5)

When the system is distributed across processes, each span carries:

```rust
struct DistributedTraceContext {
    trace_id: TraceId,        // Root span ID (links all related spans)
    parent_span_id: SpanId,   // Causality parent
    origin: NodeId,           // Which node created this span
    baggage: HashMap<String, String>,  // Propagated context
}
```

This enables cross-process trace visualization using OpenTelemetry-compatible exporters.

## Implementation

- Phase 1-2: Structured logging + in-memory trace store
- Phase 3-4: SQLite-backed trace storage + basic dashboard
- Phase 5: OpenTelemetry export + distributed trace viewer
