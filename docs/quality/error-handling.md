---
title: Error Handling
tags: [errors, recovery, logging, resilience, edge-cases]
related: [../core/event-system.md, ../core/task-system.md, ../quality/failure-mode.md, ../operations/observability.md]
glossary: [SystemError, Recovery Strategy, Error Cascading, Backoff Strategy, Poisoned Agent State]
priority: required
reading_order: 7
---

# Error Handling

Status: **Partial — Current shared error types with a Future recovery and
escalation design** as of 2026-11-12. The type hierarchy is source-backed (`crates/shared/src/error.rs`);
unless explicitly marked Current, recovery tables and escalation flows below are
target policy rather than implemented automation.

## Design Principle

Prefer typed domain errors and coded protocol errors; some adapter and internal
failures still carry strings. Every operational error needs a defined recovery
or terminal path — but the repository claims no durable trace or automated
human escalation for every failure.

```
Error → Handled → recover → resume
      → Unhandled → log → publish event → escalate or terminate
```

## Error Type Hierarchy

Source: `SystemError` in `crates/shared/src/error.rs`.

```
SystemError
 ├── Task         → DependencyFailed, Cancelled, BudgetExceeded, InvalidState,
 │                   RetryExhausted, ValidationFailed, Timeout, Interrupted
 ├── Agent        → SpawnFailed, MailboxFull, CapabilityViolation,
 │                   UnexpectedTermination, MailboxTimeout, Stalled
 ├── Repository   → SnapshotStale, FileNotFound, InvalidPath, PathRefused, Io,
 │                   InterruptedTransaction, WriteDenied, MergeConflict,
 │                   RollbackFailed, LockPoisoned, InvalidGlobPattern,
 │                   BlobTooLarge, CorruptBlob / CorruptTree,
 │                   SemanticConflict, ProposalNotFound
 ├── Build        → Compilation, TestFailure, LintViolation, SecurityPolicy
 ├── LLM          → Timeout, TokenLimit, ProviderError (kind: auth, rate_limit,
 │                   quota, network, timeout, server, invalid_request,
 │                   not_ready, invalid_response), InvalidResponse,
 │                   ContextOverflow, RateLimited
 ├── Consistency  → DeadlockDetected, LockConflict, LockTimeout, SnapshotStale
 ├── Capability   → InsufficientPermissions, ResourceOutOfScope, ActionDenied
 ├── Resource     → TokenBudgetExceeded, ConcurrencyLimitReached,
 │                   DiskQuotaExceeded, MemoryQuotaExceeded
 ├── Timeout { operation, duration }
 └── Internal(String)   // always a bug: log + escalate
```

## Error Propagation Pattern

LLM errors are caught by the agent (retry, escalate model tier, switch
provider); unrecoverable ones become `TaskFailed` events for the coordinator
and scheduler. Repository conflicts the agent cannot resolve are returned for
coordinator analysis, auto-merge attempt, rejection, or re-queue.

Component rules: LLM adapters, repositories, and the scheduler never panic —
failures are typed and returned. Agent crashes are caught by the runtime,
which terminates the agent, publishes `AgentFailed(UnexpectedTermination)`,
and continues. Subscriber failures never affect runtime correctness: slow
daemon consumers are isolated in connection-owned tasks, and broadcast lag is
repaired from retained journal cursors or closed with an explicit
snapshot-resynchronization gap.

### Daemon Client Errors (Current)

`koteli-client::ClientError` keeps connection, endpoint-file, daemon, event-gap,
frame-size, JSON/I/O, and protocol-invariant failures distinct, and reports
malformed project/user endpoint records during discovery. A future endpoint
schema yields `UnsupportedEndpointVersion`, never a misread record.
`ProtocolViolation` covers response/chat/subscription ID mismatches,
wrong-shaped frames, unsupported versions, and missing/invalid RPC results —
terminal for the operation on the single-flight connection model; the client
never silently discards a frame. `ConnectionClosed` means EOF before a
required response; `FrameTooLarge` fires before allocating the body.
`EventGap` is not a transport retry: refresh snapshots and resume from
`gap.next_cursor`; `checkpoint()`/`reconnect()` handle ordinary disconnects
only.

## TUI and chat backpressure (Current)

Chat event/stream channels are bounded: async producers await capacity. The
HTTP providers' SSE reader (`drive_sse_stream`) collects each event's deltas
and awaits room for them, so a burst of events in one network read waits for
the consumer instead of failing the call. A producer that cannot await uses
`try_send_stream_delta`, where a full 64-item stream is `ChatStreamSaturated`.
A closed presentation receiver is ignored because the final provider/RPC
response stays authoritative. Daemon
command/result and shell-input failures surface as visible connection/chat
status; dropping an owner cancels or joins its work (detached tasks are not a
recovery strategy). GUI events flow through the bounded active-client gateway
with visible disconnect/operation errors. Session persistence rejects future
versions and malformed records; committed partial transactions replay
idempotently at startup, uncommitted staging is removed, and legacy migration
writes version 1 only after successful decode — errors never silently discard
history.

## Recovery Strategies

Target policy (not automated):

```rust
enum RecoveryStrategy {
    RetrySame { max_attempts: u8, backoff: BackoffStrategy },
    RetryEscalateModel { max_attempts: u8 },
    RetryWithContext { extra_info: String },
    RollbackAndRetry { snapshot: SnapshotId },
    CancelCascade,
    EscalateToHuman { reason: String },
    WaitAndRetry { duration: Duration },
}
```

| Error | Default Recovery | Escalation |
|-------|-----------------|------------|
| LLM Timeout | RetrySame (exponential backoff, 3 attempts) | Escalate model tier |
| LLM RateLimited | RetrySame (exponential+jitter, follow Retry-After) | Switch provider |
| LLM InvalidResponse | RetryWithContext (attach raw output) | Escalate model tier |
| LLM TokenLimit | RetryWithContext (shrink context/output) | Escalate to powerful model |
| Repo SnapshotStale | RollbackAndRetry (rebase on latest) | Human (if >3 retries) |
| Repo MergeConflict | Auto-merge attempt → RollbackAndRetry | Human |
| Repo SemanticConflict | CancelCascade (affected tasks) | Coordinator review |
| Build Compilation | RetryWithContext (pass compiler errors) | Escalate model tier |
| Task BudgetExceeded | RetryWithContext (reduce scope) | Human |
| Agent MailboxFull | WaitAndRetry (backpressure relief) | Terminate agent |
| Consistency Deadlock | RollbackAndRetry (lower-priority task) | Human |
| CapabilityViolation | Immediate escalation (security) | Terminate agent |
| Resource TokenBudgetExceeded | WaitAndRetry (next budget window) | Human |
| Internal(String) | Always escalate (bug) | Log + terminate |

## Edge Case: Error Cascading

Current runtime behavior (`crates/core/src/runtime/`): when a dependency
reaches a terminal failed/cancelled state, dependents are cancelled — the
runtime publishes `TaskBlocked` then `TaskFailed(DependencyFailed { task_id,
reason })` for each blocked dependent. There is no strict/relaxed dependency
semantic in code; partial-progress reuse across a failed dependency is future
policy, not current behavior. Coordinators log the causal chain, retry the
failed task while budget remains, and escalate to a human on exhaustion.

## CLI boundary (Current)

`koteli-cli` maps every failure to one non-success category at the presentation boundary:

| Exit | Category | Boundary rule |
|---:|---|---|
| 1 | internal | invariant, malformed typed result, uncategorized legacy RPC, local I/O bug |
| 2 | invalid input | parser/ID/path/config validation, coded invalid/not-found RPC |
| 3 | unavailable | connect/disconnect, retention gap, closed task stream, timeout |
| 4 | unsupported | deliberately absent operation (e.g. JSON output from interactive `chat`) |
| 5 | operation failed | task failure, coded conflict/permission/provider rejection |

Status `0` is reserved for completed operations and documented valid no-ops.
Handlers return `CliError`; `main` prints once to stderr and returns the
mapped status, keeping structured stdout parseable. `ClientError::Daemon`
retains optional `ProtocolErrorCode`; the gateway maps known codes and treats
uncoded legacy errors as internal rather than guessing from message text.
Event gaps are unavailable/resynchronization failures; terminal task failures
render first, then return `OperationFailed`.

## Logging Conventions

```
[timestamp] [severity] [component] [error_code] [message] {structured_context}
```

Severities: `ERROR` (failure needing intervention), `WARN` (transient,
auto-recovered), `INFO` (system events, state transitions), `DEBUG` (trace
detail), `TRACE` (per-event hops). Always include model, durations, retry
count, task ID, and agent ID where applicable.

## Edge Case: Poisoned Agent State

On invalid internal state (corrupted memory, contradictory reasoning,
detected hallucination): validation or semantic checks catch it →
`AgentError::UnexpectedTermination`, snapshot destroyed → retry the task with
a fresh agent instance, a different provider, and failure history in context →
escalate to human if still failing.

`AgentError::Stalled(reason)` (I-075): a worker's attempt made no progress
(its calls kept failing, it repeated one call, or it wrote nothing for long)
and a stronger tier is declared; the runtime continues it from its
checkpoint on that tier, once per task
([model router](../operations/model-router.md#what-exists-today)).

## Edge Case: Split-Brain (Distributed Mode, Future)

No leader election exists today. The design reserves Raft-style terms:
conflicting coordinators tie-break, the loser rolls back uncommitted work,
the log replays from the last consistent checkpoint, and a human is notified.

## Related documents

- [Event system](../core/event-system.md)
- [Task system](../core/task-system.md)
- [Failure Mode Catalog](../quality/failure-mode.md)
- [Observability](../operations/observability.md)
