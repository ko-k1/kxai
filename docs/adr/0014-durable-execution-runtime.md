---
title: "ADR-0014: Agents Run as Durable, Event-Driven Executions"
tags: [adr, decision, runtime, lifecycle, persistence, events, async-tools]
related: [../core/execution-runtime.md, 0013-adaptive-orchestration.md, 0010-semantic-world-direction.md, 0001-event-driven-runtime.md, 0002-actor-model.md, ../core/scheduler.md, ../core/event-system.md]
glossary: [Execution Slice, Execution Snapshot, Lifecycle State]
priority: required
reading_order: 14
---

# ADR-0014: Agents Run as Durable, Event-Driven Executions

Status: **Accepted decision; Partial behavior** as of 2026-11-02. Only the
lifecycle model and the snapshot store exist; the runtime does not use them
yet. [Execution Runtime](../core/execution-runtime.md) holds the design and
[`dev/gaps.md`](../../dev/gaps.md#durable-execution-runtime-adr-0014) tracks
each slice.

**Date:** 2026-11-02

## The user's intent

The project owner brought a proposal (*KXAI — Async Agent Runtime &
Orchestration Integration*, drawing on the Hydro Infinity runtime and its RAP
protocol) and asked, in their words:

> pls wire this architecture. for implementation.

The proposal's closing principle: runtime mechanisms provide the execution
substrate, not the intelligence. The runtime decides when and how agents run;
adaptive orchestration ([ADR-0013](0013-adaptive-orchestration.md)) decides
which agents run and with what authority; the cognitive layer decides what
they understand, decide, and verify.

## Context

- Every agent is a Rust future that lives until its task ends. A worker
  waiting on a tool, a human, or child tasks keeps its whole state in memory;
  a daemon restart loses every running task.
- `TaskState` drives execution. `AgentState` models nine agent states that
  nothing uses.
- A parent waiting on children gives its scheduler slot back
  (`capacity_yielding_tasks`), the one existing step toward "a waiting agent
  holds no worker".
- The event journal is bounded and volatile; there are no message ids,
  deduplication, or correlation beyond a parent event.

## Decision

1. **Execution slices.** An agent runs in bounded slices: load state, run at
   most one model completion, persist the completed turn, dispatch its
   operations, release the worker. A slice never waits on an external
   operation.
2. **A durable lifecycle.** Ten states (`created`, `ready`, `running`,
   `waiting`, `suspended`, `resuming`, `completed`, `failed`, `cancelled`,
   `archived`) with transitions validated by one rule. Leaving `failed` takes
   an explicit recovery. `completed` means the execution ended, never that
   the task is verified.
3. **Separate state domains.** Execution state is persisted apart from the
   conversation, and cognitive and world state appear in it as versioned
   references owned by other layers.
4. **At-least-once delivery with deduplication**, FIFO per agent and
   concurrency across agents. Never claim exactly-once execution: recovery
   tracks each external operation through seven states and only ever
   re-dispatches one known never to have been sent.
5. **Local first.** Snapshots live under `~/.koteli/runtime/<project-hash>/`,
   one JSON file per agent, replaced atomically. No queue, database, or
   distributed worker until the local model is correct.
6. **The runtime makes no cognitive decisions.** It never grows a team
   because capacity is free and never treats a finished execution as a
   verified result.

## Delivery

The proposal's six phases are delivered one slice per session. Phase 1
(runtime foundation) is split into R1–R4; the
[execution runtime page](../core/execution-runtime.md#delivery-slices) lists
them. Later phases (event system, async tools, agent network, semantic
integration, distributed runtime) each get their own plan.

## Consequences

- Restart recovery becomes possible without re-running work blindly.
- A new persisted format (`snapshot_version` 1) exists and follows the
  [compatibility rules](../../.agents/rules/compatibility.md) from its first
  release.
- `AgentState` is superseded by `LifecycleState`; it is removed once the
  runtime drives the new lifecycle (R2).

## Related documents

- [Execution Runtime](../core/execution-runtime.md)
- [ADR-0013: Adaptive Orchestration](0013-adaptive-orchestration.md)
- [ADR-0010: Semantic World Direction](0010-semantic-world-direction.md)
- [Scheduler](../core/scheduler.md)
- [Event System](../core/event-system.md)
