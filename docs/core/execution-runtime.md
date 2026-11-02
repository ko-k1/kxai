---
title: Execution Runtime
tags: [runtime, lifecycle, persistence, recovery, snapshots]
related: [../adr/0014-durable-execution-runtime.md, scheduler.md, task-system.md, event-system.md, adaptive-orchestration.md, ../agents/agent-model.md]
glossary: [Execution Slice, Execution Snapshot, Lifecycle State]
priority: required
reading_order: 14
---

# Execution Runtime

Status: **Partial** as of 2026-11-02. The lifecycle model, execution
snapshots, and a file-backed snapshot store exist in code; the runtime does
not drive them, so agents still run as in-memory futures and a restart still
loses running work. The runtime records where each task's time goes (S1),
holds back tasks whose writes overlap a running one, and keeps a human's
gate answer off the deadline (S2a).
Every other slice under [Delivery slices](#delivery-slices) is Future.

Decided by [ADR-0014](../adr/0014-durable-execution-runtime.md).

## Goal

Agents should not stay resident while they wait. The runtime persists an
agent's execution state, releases its worker, and resumes it when an event it
waits for arrives, including after the daemon restarts.

## Lifecycle

`koteli_core::execution::LifecycleState` has ten states. `check_transition`
accepts these moves and refuses every other:

| From | To | Cause |
|---|---|---|
| `created` | `ready` | execution |
| `ready` | `running`, `cancelled` | execution |
| `running` | `completed`, `failed`, `waiting`, `cancelled` | execution |
| `waiting` | `suspended`, `cancelled` | execution |
| `suspended` | `resuming`, `cancelled` | execution |
| `resuming` | `ready`, `failed` | execution |
| `completed` | `archived` | execution |
| `failed` | `ready` | recovery only |

Two moves go beyond the proposal: `ready -> cancelled`, because the runtime
already cancels queued tasks, and `resuming -> failed`, so a snapshot that
cannot be rebuilt does not leave the agent stuck. `completed`, `cancelled`,
and `archived` are terminal. Only `running` and `resuming` hold a worker.

`Lifecycle` wraps one agent's state and changes it only through
`check_transition`; a refused move leaves the state as it was.

## Execution snapshots

`ExecutionSnapshot` is what the runtime needs to rebuild an execution
without process memory:

- `snapshot_version` (1) and the store `revision`;
- `agent_id`, `task_id`, `lifecycle_state`;
- `conversation_revision` and `permission_revision`;
- `last_processed_message_id`, an opaque id until the event system defines
  message ids;
- `cognitive_state_ref` and `world_state_ref`: versioned references, never
  copies of another layer's state;
- `pending_operations`, each with an `OperationStatus` from
  `not_dispatched` to `result_committed`. Only `not_dispatched` is safe to
  dispatch again: past that point the tool may have run.

`ExecutionSnapshot::decode` reads the version before the body and refuses
any version but 1, unknown fields, and torn files.

## Snapshot store

`ExecutionStore` is the port (`save`, `load`, `list`, `remove`). A save must
carry revision 0 for a new agent or one above the stored revision; anything
else is a `StaleRevision` error and writes nothing. `list` returns unreadable
snapshots beside the good ones, so one corrupt file neither blocks recovery
nor disappears silently.

`koteli_infrastructure::execution_store::FileExecutionStore` keeps one
`agent-<uuid>.json` per agent under
`~/.koteli/runtime/<project-hash>/`, where the hash is the first 16 hex
digits of BLAKE3 over the canonical project root. Each save writes a synced
temporary file, renames it over the old one, and syncs the directory, so a
crash leaves the previous snapshot readable.

## Delivery slices

R1 came first. The remaining slices were reordered on 2026-11-02 to go
where time and tokens are actually spent (cold validation builds, retries
caused by timeouts, late compile feedback, colliding tasks) before restart
durability, which helps none of them:

| Slice | Outcome | Status |
|---|---|---|
| R1 | Lifecycle model, snapshots, store port, file store | Partial: built, not wired |
| S1 | Measure: per-task timing by attempt, check durations and timeouts, the validation corpus ([task system](task-system.md#timing)) | Current |
| S2a | Overlapping writes wait at dispatch ([scheduler](scheduler.md#overlapping-writes)); a human answering the completion gate is kept off the deadline ([workflow](workflow.md)) | Current |
| S2b | Clients skip event variants they do not know; the runtime drives lifecycle states (adding `waiting -> running`), publishes lifecycle changes, and saves snapshots | Future |
| S3 | Warm validation: persistent per-project build slots under `~/.koteli/runtime/<project-hash>/` behind a resource queue, a cold-start limit, and a timed-out check re-validated as incomplete instead of re-running the model | Future |
| S4 | A worker tool that type-checks its change before it finishes | Future |
| S5 | Concurrent tool calls for tools declared safe, including several delegations in one chat turn | Future |
| S6 | Ordered plan steps, only if S1's numbers show long chains of coupled steps | Future |
| S7 | R3 and R4: execution slices for the code worker and restart recovery | Future |

Later phases of ADR-0014 (unified input messages and deduplication, async
tool dispatch, agent mailboxes and reports, semantic state references, a
distributed runtime) are Future and unplanned.

## Verification and limits

- `cargo test -p koteli-core execution` covers every transition pair for both
  causes, snapshot round trips, version and unknown-field refusal, and pinned
  field names.
- `cargo test -p koteli-infrastructure execution_store` covers save and load,
  stale revisions, unreadable and misplaced files, removal, and per-project
  directories.
- Nothing writes snapshots yet, so no file appears under `~/.koteli/runtime`.

## Related documents

- [ADR-0014: Durable Execution Runtime](../adr/0014-durable-execution-runtime.md)
- [Scheduler](scheduler.md)
- [Task System](task-system.md)
- [Event System](event-system.md)
- [Adaptive Orchestration](adaptive-orchestration.md)
