---
title: Event system
tags: [events, communication, journal, subscriptions, errors]
related: [../architecture/architecture.md, ../agents/agent-model.md, scheduler.md, ../operations/observability.md, ../quality/error-handling.md]
glossary: [Event, Event Bus, Event Journal, Subscription, Reasoning Log, SystemError]
priority: required
reading_order: 4
---

# Event system

Status: **Current single-process observation behavior; durable and distributed
streams are Future** as of 2026-11-05.

## Contract

`EventBus` is an observation boundary. Runtime correctness uses its bounded
command and worker-outcome channels plus `RuntimeHandle` snapshots; a slow or
disconnected event consumer cannot determine a task transition.

Publishing performs these steps in order:

1. create an `EventRecord`;
2. append it to the configured `EventJournal`;
3. broadcast the plain `Event` to filtered in-process observers;
4. broadcast the cursor-bearing `EventNotification` used by daemon
   subscriptions.

A journal append error makes `publish` fail. Having no live receivers is not
an error. Tokio broadcast lag is expected and is repaired from retained
history when possible.

## Owned types

Cross-package event values live in `koteli-shared`:

```rust
pub struct EventRecord {
    pub id: EventId,
    pub timestamp: DateTime<Utc>,
    pub agent_id: Option<AgentId>,
    pub event: Event,
    pub reasoning: Option<String>,
    pub parent_id: Option<EventId>,
}
```

The current `Event` enum declares these groups:

- task lifecycle: `TaskCreated`, `TaskStarted`, `TaskCompleted`, `TaskFailed`,
  and `TaskBlocked`; `TaskStale` when another task's commit changed files a
  running task's worker read, or files that files it read depend on
  (`affected`) ([consistency model](consistency-model.md));
- agent lifecycle: `AgentSpawned`, `AgentReady`, `AgentCompleted`, and
  `AgentFailed`;
- graph presentation: `AgentNodeSpawned`, `AgentNodeThinking`,
  `AgentNodeToolCall`, and `AgentNodeOutput`;
- model observation: `AIThinkStarted`, `AIThinkCompleted`, `AIThinkToken`, and
  `LLMCallCompleted`;
- repository observation: `SnapshotCreated`, `ChangeProposed`,
  `CommitAccepted`, `CommitRejected`, and `RollbackInitiated`;
- declared build/test observation: `BuildStarted`, `BuildFailed`,
  `BuildPassed`, `TestPassed`, and `TestFailed`;
- declared semantic/resource observation: `SchemaChanged`,
  `InterfaceChanged`, `OwnershipChanged`, `LockAcquired`, `LockReleased`,
  `ConflictDetected`, and `ResourceWarning`;
- `Tick`.

An enum variant is a serialization contract, not proof of a producer. The
current production tree does not construct the declared build/test,
semantic/lock/resource, or rollback variants. Semantic locking, a build-event
pipeline, and resource-domain scheduling must not be inferred from their
presence.

`Event::task_id()` and `Event::agent_id()` provide the current relationship
lookup used by filters. Repository/build/semantic variants without those
explicit relationships do not become task- or agent-related automatically.

Events may contain the shared `SystemError` hierarchy. Its authoritative
definition is `crates/shared/src/error.rs`; the
[error-handling guide](../quality/error-handling.md) describes the current
categories. This page intentionally does not copy the enum.

## Bounded journal and live channels

The default `EventBus` uses:

| Resource | Current bound |
|---|---:|
| Plain-event broadcast channel | 256 |
| Cursor-notification broadcast channel | 256 |
| `InMemoryEventJournal` retention | 4096 records |

`EventCursor` is a process-local `u64`. Cursor zero is the first record and
`next_cursor` is the cursor that will be assigned to the next append.
`EventJournal` exposes append, replay, oldest cursor, total event count, and
retained task/agent lookups.

The in-memory implementation removes the oldest record after reaching its
configured retention. Replay returns:

- retained records plus the next cursor;
- `HistoryGap` when the requested cursor predates retained history;
- `CursorAhead` when the request is beyond the next cursor.

The journal is volatile. It is not event sourcing for state reconstruction,
an audit log, a rollback log, a durable queue, or an exactly/at-least-once
delivery guarantee.

## In-process filters

`EventFilter` supports:

- `All`;
- nested `Any`;
- an exact enum discriminant;
- `TaskRelated(TaskId)`;
- `AgentRelated(AgentId)`;
- `FailureEvents`.

`EventSubscription::recv` skips non-matching live events. It still exposes
Tokio broadcast errors, including lag and closure; it does not replay by
itself.

## Daemon subscription protocol

TCP clients subscribe on a dedicated connection using a validated
`SubscribeFilter`:

- `all`;
- `task` with a typed `TaskId`;
- `agent` with a typed `AgentId`.

`SubscribeParams.cursor` is the next cursor the client requires. The
application subscription service:

1. replays retained matching records;
2. consumes cursor-bearing live notifications;
3. de-duplicates the replay/live race;
4. retries from the next required cursor after recoverable broadcast lag;
5. emits a terminal `EventGap` if history cannot repair the stream.

`EventFrame.cursor` and HTTP SSE `id` identify the delivered record.
`EventGap` reports its reason, requested and last-delivered cursors, oldest
available and next cursors, and `resync_required`. After a terminal gap, a
client refreshes authoritative task/status snapshots before opening another
subscription.

For the current compatibility window, decoding also accepts an event frame
without `cursor` (defaulting to zero) and both object and bare-number
unsubscribe parameters. Current writers emit the canonical current shapes.

HTTP SSE exposes the all-events stream. Task/agent filtering is currently a
TCP subscription feature.

## Versioning

RPC request and response envelopes carry the protocol version. Individual
`Event` variants and the volatile journal do not carry a separate schema
version. Compatible wire changes use Serde defaults and golden fixtures;
incompatible protocol versions fail with a coded unsupported-version error.

A daemon adds `Event` variants over time. The typed client skips an event
frame whose envelope decodes (subscription id, cursor, record id and
timestamp) but whose event does not: it advances its cursor, counts the frame
(`EventStream::skipped_events`), and logs a warning. Everything around the
event stays strict: a frame for another subscription, or one that is not an
event record at all, is still a protocol violation. The dashboard ignores
event names it does not handle.

## Future work

Not implemented:

- durable journal recovery after process restart;
- consumer groups or distributed stream ownership;
- exactly-once or at-least-once durable delivery;
- using the event journal to reconstruct runtime state or repository history;
- a separate version on every event variant.

## Related documents

- [Architecture](../architecture/architecture.md)
- [Scheduler](scheduler.md)
- [Observability](../operations/observability.md)
- [Error handling](../quality/error-handling.md)
- [Glossary](../glossary.md)
- [ADR-0001](../adr/0001-event-driven-runtime.md)
