---
title: Observability
tags: [observability, tracing, metrics, logging, monitoring]
related: [../core/event-system.md, ../core/workflow.md, ../operations/model-router.md, ../core/scheduler.md]
glossary: [Observability, Tracing, Metrics, Reasoning Log, Structured Logging, Span Tree]
priority: required
reading_order: 6
---

# Observability

Status: **Partial — Current metrics endpoint, event-based views, and OTLP export of delegated tasks as traces, with a Future tracing design** as of
2026-11-19. Unless explicitly identified as current, the architecture and
examples below are future requirements.

> **⚠️ Design document, partly built.** The span-based tracing, the reasoning
> log, and the metrics collection described below are **not implemented**,
> except the [trace export](#trace-export) of delegated tasks.
> What exists is owned by other pages: the event journal and the
> `trace`/`log` commands ([event system](../core/event-system.md)), the
> agent graph with per-agent metrics in the TUI, dashboard, and GUI
> ([node graph](node-graph.md)), the audit trail
> ([security model](../core/security-model.md#audit-trail)), per-task timing
> and cost ([task system](../core/task-system.md#timing)), and the
> [metrics endpoint](#metrics-endpoint) on this page.
> [`dev/gaps.md`](../../dev/gaps.md#observability) has each component's state.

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

## Trace export

Current (I-042 S2), built from the [design](#trace-export-design). When
`[telemetry] otlp_endpoint` in `~/.koteli/koteli.toml`, or else
`OTEL_EXPORTER_OTLP_ENDPOINT` in `kotelid`'s environment, names an
OTLP/HTTP endpoint ([configuration](../architecture/configuration.md)), the
daemon exports each delegated task as part of one trace per chat turn,
posting OTLP JSON to `<endpoint>/v1/traces`; without one, no exporter runs.

- **Spans**: `chat.turn` → `task` (sub-tasks under their parent task) →
  `attempt` → `agent` → `model.call` and `tool.call`, and `attempt` →
  `workflow` → `check`, with the attributes of the
  [span tree](#span-tree). A task created while no turn of its session runs
  starts a trace of its own. Check spans are laid end to end from their
  recorded durations, and each model call starts where the agent's previous
  model call, tool call, or think began, since no event marks a call's
  start (both `koteli.timing.reconstructed`).
- **What leaves the machine**: only the allowlisted attributes, ids, names,
  states, counts, durations, and costs; never prompts, answers, tool
  arguments or results, file contents, error text, task descriptions, or
  target paths ([what never leaves](#what-never-leaves-the-machine)).
- **How**: one reader of the journal (`koteli_application::daemon::TraceExport`),
  owned by the daemon, starts at the cursor of its start, so an export
  never resends what an earlier run journaled; it folds events into spans
  (`TraceFold`), reads each finished task's timing for its attempts and
  checks, and posts batches of up to 512 spans every 2 s
  (`koteli_infrastructure::otlp`, over the `reqwest` client koteli already
  uses). At most 4,096 finished spans wait, oldest dropped first, and at
  most 1,024 spans of each kind are held open. A refused or failed post
  drops its batch and is logged once per failure streak; no export
  failure reaches a task or a turn.
- **Counted** on `GET /metrics` as `koteli_trace_spans_exported_total` and
  `koteli_trace_spans_dropped_total`, present only while an exporter runs.

Not built: OpenTelemetry metrics or logs, traces across hosts, and a viewer
of koteli's own; the in-process daemon of `koteli-cli chat` exports nothing.

### Live check (2026-11-19)

I-042 S3 ran one delegated task through the
[live delegation check](../../.agents/skills/live-check-delegation/SKILL.md)
(a scratch `kotelid` with its own `HOME`, ports 47110/47111, and the stub
model) with `[telemetry] otlp_endpoint = "http://127.0.0.1:47120"`,
exporting to a real OpenTelemetry Collector (`otelcol` 0.165.0, the
release's SHA-256 checked) with an OTLP/HTTP receiver and the `debug`
exporter at `detailed` verbosity. `koteli-cli ask --yes "TARGETS: notes.md"`
merged the task, and the stub's worker made two model calls around one
`write_file`:

```text
task task-01a1f3a5-2f2f-7c31-aa54-96eb8ec0e037 Merged: Append a marker comment to each target.
koteli_trace_spans_exported_total 14
koteli_trace_spans_dropped_total 0
```

The collector received one trace (`01a1f3a52f2078b081af317d2cc52e8d`) of
14 spans; their names, parents, and durations, from its log:

```text
chat.turn                                      284.7 ms  outcome completed
└─ task         implement, low, single, Merged  31.7 ms  verification PARTIAL
   └─ attempt   1, committed, 20/10 tokens      29.2 ms
      ├─ agent  model stub                      22.2 ms
      │  ├─ model.call  10/5 tokens              7.4 ms  reconstructed
      │  ├─ tool.call   write_file               0 ms
      │  └─ model.call  10/5 tokens              9.2 ms  reconstructed
      └─ workflow                                7.0 ms
         └─ check ×6  UTF-8 passed, TypeCheck skipped, Lint skipped,
                      SourcePolicy passed, Tests skipped, Semantic passed
```

The collector's log holds none of the target path, the file's text, the
request, or the API key (`grep -c -E "notes\.md|touched|stub-key|TARGETS|Old line"`
counts 0). No commit span exists: the attempt's `koteli.outcome` carries
the commit outcome, as the [span tree](#span-tree) has it.

The first S3 run found a defect in S2: a worker's two model calls arrived
as one `model.call` span over its whole think loop, carrying the last
call's tokens. Each call is now its own span (#365), which the run above
shows.

## Trace export (design)

Status of this section: design, I-042 S1 (2026-11-19); accepted by the
user ("confirm recommendation": option B, the span tree and allowlist
without target paths, and the user-level `[telemetry] otlp_endpoint` key
with `OTEL_EXPORTER_OTLP_ENDPOINT` as fallback), built by S2
([trace export](#trace-export)), and seen live by S3
([live check](#live-check-2026-11-19)). It makes the [tracing architecture](#tracing-architecture-future)'s
last stage, "OTel export", buildable for one case: a delegated task followed
as one trace in a standard OpenTelemetry viewer (Jaeger, Grafana Tempo, an
OpenTelemetry Collector), from the chat turn that delegated it to each
model call, tool call, and check. The trace store and the viewer stay the
viewer's; koteli only exports.

### Evidence

- **No spans exist.** `info_span!`, `debug_span!`, and `#[instrument]`
  appear nowhere in `crates/` or `apps/`; the daemon emits log events
  through `tracing_subscriber::fmt` (`apps/kotelid/src/main.rs`). The
  `tracing` spans row of [`dev/gaps.md`](../../dev/gaps.md#observability)
  means those log events.
- **No OpenTelemetry crate** is in the workspace. `reqwest` 0.12 (JSON,
  rustls) already is, in `koteli-infrastructure` (`crates/infrastructure/Cargo.toml`),
  and so is `serde_json`.
- **The journal already records each operation's start and end**, each
  `EventRecord` with a `timestamp` and an optional `parent_id`
  (`crates/shared/src/event.rs`):
  - a chat turn: `ChatTurnStarted` / `ChatTurnEnded` (`session`, `turn_id`,
    `outcome`);
  - a task: `TaskCreated`, `TaskStarted`, then `TaskCompleted` or
    `TaskFailed`;
  - an attempt's agent: `AgentNodeSpawned` (`id`, `parent_id`, `task_id`)
    to `AgentNodeOutput`, with `AgentLifecycleChanged` between;
  - a model call: `AIThinkStarted` (`model`) to `AIThinkCompleted`
    (`token_usage`, `latency_ms`), and `LLMCallCompleted` with the call's
    usage;
  - a tool call: `AgentNodeToolCall` at its end, with `duration_ms`;
  - a commit: `CommitAccepted` / `CommitRejected`.
- **Checks have durations but no events.** Each attempt's checks, with
  `run.duration_ms` and timeouts, and the attempt's agent, human-wait, and
  workflow durations are in `AttemptTiming` (`crates/core/src/runtime/timing.rs`),
  read through `get_task` ([task system](../core/task-system.md#timing)).
  Validation runs its checks one after another.
- **A reader of the journal never slows the runtime.** The agent graph
  folds every event from a cursor and, when it falls behind the journal's
  retention, notes a gap and continues from the oldest event kept
  (`fold_events`, `crates/application/src/daemon/graph.rs`). Records are
  masked for known secrets before they are journaled or broadcast
  (`RecordMask`, `crates/core/src/event.rs`; `crates/infrastructure/src/secret_mask.rs`).
- **Some events carry text that must not leave the machine**: prompts and
  answers (`AgentNodeMessage`, `AgentNodeThinking`, `AIThinkToken`), tool
  arguments and results (`AgentNodeToolCall`), and error messages, which can
  quote files.

### Options

- **A. `tracing` spans exported by `tracing-opentelemetry`.** Add spans in
  the runtime, the tool loop, the workflow, and the chat turn, and a
  `tracing-opentelemetry` layer with an `opentelemetry-otlp` exporter. It
  needs four new production crates (`opentelemetry`, `opentelemetry_sdk`,
  `opentelemetry-otlp`, `tracing-opentelemetry`) whose versions break
  together often, plus protobuf or gRPC under them. Every agent runs in a
  task the runtime spawns, so each `spawn` must carry its parent span by
  hand, and every span added is new code on the hot paths.
- **B. Spans built from the event journal, sent by a small OTLP/HTTP JSON
  exporter.** One reader folds journal events into spans, as the graph
  does, and posts finished spans to `<endpoint>/v1/traces` as OTLP JSON
  (`Content-Type: application/json`, which the OTLP/HTTP specification
  defines and the Collector, Jaeger, and Tempo accept) with the existing
  `reqwest`. No new crate, and no change to the runtime, agents, or tool
  loop. Check spans come from the attempt's recorded timing.
- **C. Option B's spans exported by the OpenTelemetry SDK.** The same fold,
  handed to `opentelemetry_sdk`'s batch exporter. It gives the SDK's
  batching and retry, for two to three new crates.

### Span tree

One trace per chat turn. A task not delegated by a running turn (one a
restart resumed) starts a trace of its own.

| Span | From → to | Attributes |
|---|---|---|
| `chat.turn` (root) | `ChatTurnStarted` → `ChatTurnEnded` | `koteli.session`, `koteli.turn_id`, `koteli.outcome` |
| `task` | `TaskCreated` → `TaskCompleted` / `TaskFailed` | `koteli.task_id`, `koteli.kind`, `koteli.risk`, `koteli.mode`, `koteli.state`, `koteli.verification`; a sub-task's parent is its parent task's span, a root task's the turn of its session that was running when it was created |
| `attempt` | `AgentNodeSpawned` → the attempt's workflow end | `koteli.attempt`, `koteli.outcome`, `koteli.failure`, `koteli.human_wait_ms`, token counts, `koteli.cost_usd` when priced |
| `agent` | `AgentNodeSpawned` → `AgentNodeOutput` or the agent's failure | `koteli.agent_id`, `koteli.model` |
| `model.call` | one per `LLMCallCompleted`, from the previous boundary of the agent's think (`AIThinkStarted`, the last call, or the last `AgentNodeToolCall`) to the call's end; `AIThinkStarted` → `AIThinkCompleted` when no call reported telemetry | `gen_ai.request.model`, `koteli.tokens` (that call's), `koteli.timing.reconstructed`, and `gen_ai.usage.input_tokens` and `gen_ai.usage.output_tokens` when the provider reported them |
| `tool.call` | `AgentNodeToolCall`'s time less its `duration_ms` → that time | `koteli.tool` |
| `workflow` | the agent's end → the attempt's end | — |
| `check` | from the recorded timing, laid end to end in order | `koteli.check`, `koteli.status`, `koteli.timed_out`, `koteli.timing.reconstructed = true` |

Ids: a 16-byte trace id and 8-byte span ids drawn at random when a span
opens; status `ERROR` for a failed task, attempt, or check, with the
failure kind as `koteli.failure`, never the error text.

### What never leaves the machine

The exporter writes an allowlist of attributes, never an event's text:
ids, names of models, tools, and checks, states, kinds, counts, durations,
and costs. Not exported: prompts, answers, reasoning, tool arguments and
results, file contents, error messages, task descriptions, acceptance
criteria, and the questions of `ask_human`. Target paths are left out too,
so a trace names no file of the project.

### Configuration and cost

- Off by default. On when `[telemetry] otlp_endpoint` in
  `~/.koteli/koteli.toml` names an endpoint (for example
  `http://127.0.0.1:4318`), or else when the standard
  `OTEL_EXPORTER_OTLP_ENDPOINT` is set; read at daemon start, like every
  daemon setting ([configuration levels](../architecture/configuration.md#configuration-levels)).
  A project's `.koteli/koteli.toml` cannot set it, so a repository cannot
  send its user's traces elsewhere.
- Off, nothing runs: no reader, no task, no connection.
- On, one reader task, owned by the daemon and joined at shutdown, folds
  events and posts a batch every 2 s or at 512 spans; at most 4,096
  finished spans wait, the oldest dropped first. A failed post is logged
  once per failure streak and its spans dropped; no export failure reaches
  a task or a turn. Open spans are bounded too (a span still open after
  the task's deadline, or after a daemon restart, is dropped).
- `GET /metrics` gains `koteli_trace_spans_exported_total` and
  `koteli_trace_spans_dropped_total`.

### Recommended shape

Option B: no new dependency, nothing on the hot paths, and the journal's
replay means a slow collector costs spans, never runtime work. The fold
(events and recorded timing to spans) is a pure function in
`koteli-application`; the OTLP/HTTP JSON client lives in
`koteli-infrastructure` beside its other HTTP clients; `kotelid` starts the
reader when configured.

S2 acceptance:

1. A test, seen failing first, delegates a task through a real runtime to a
   scripted worker that makes a model call and a tool call; a local fake
   OTLP receiver gets one trace whose spans nest `chat.turn` → `task` →
   `attempt` → `agent` → `model.call` and `tool.call`, and `attempt` →
   `workflow` → `check`, with the attributes above.
2. The same run's exported body holds none of the prompt, the tool's
   arguments or result, the file's content, or the task description.
3. With no endpoint configured nothing is started and nothing is sent; with
   an endpoint that refuses, the task still merges and
   `koteli_trace_spans_dropped_total` counts the spans.
4. A sub-task's `task` span is a child of its parent task's span.

S3 then exports a live delegated task through the stub-model check to a
local receiver.

### Constraints

- Export reads what the runtime recorded; it never drives core state, and
  lag never blocks the runtime ([rust rules](../../.agents/rules/rust.md#concurrency)).
- Every spawned task has an owner and an observed join; the batch queue is
  bounded.
- No new production dependency without approval; option B needs none.
- A new config key is a compatible addition ([compatibility](../../.agents/rules/compatibility.md)),
  named in [configuration](../architecture/configuration.md) in the same
  change, as the new metrics are on this page.

### Unknowns

- Check spans are laid end to end from durations, so their start times are
  approximate; whether a viewer reader minds is open.
- Whether `TaskCreated` alone finds the delegating turn when two turns of
  one session overlap; the fold uses the session's running turn, and a
  task created between turns starts its own trace.
- How large real traces get: a task with dozens of tool calls per attempt
  stays within the batch bounds, but a long session's turn span may hold
  hundreds of spans.
- Whether OTLP JSON is accepted unchanged by every viewer users run: S3
  saw the OpenTelemetry Collector accept it; Jaeger and Grafana Tempo are
  UNVERIFIED.

### Decisions (accepted 2026-11-19)

1. Option B (recommended), A, or C. A and C need new production crates.
2. The span tree and the attribute allowlist above, target paths left out
   (recommended), or with target paths.
3. The `[telemetry] otlp_endpoint` key with `OTEL_EXPORTER_OTLP_ENDPOINT`
   as fallback, user-level only (recommended), or the environment variable
   only.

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
| `koteli_journal_failed_appends_total` | counter | Events the durable journal failed to append since the daemon started, so neither stored nor broadcast ([durable journal](../core/event-system.md#durable-journal)); absent when events are kept in memory only |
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
| `koteli_connections_waiting{listener}` | gauge | Connections waiting to authenticate, per listener (`tcp`, `http`) ([daemon throttling](../core/security-model.md#daemon-throttling)) |
| `koteli_connections_evicted_total{listener}` | counter | Waiting connections closed to make room for newer ones, per listener |
| `koteli_trace_spans_exported_total` | counter | Trace spans the OTLP exporter delivered ([trace export](#trace-export)); absent without an endpoint |
| `koteli_trace_spans_dropped_total` | counter | Trace spans dropped: refused or failed posts, or past the export queue; absent without an endpoint |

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
