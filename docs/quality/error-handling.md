---
title: Error Handling
tags: [errors, recovery, logging, resilience, edge-cases]
related: [../core/event-system.md, ../core/task-system.md, ../quality/failure-mode.md, ../operations/observability.md]
glossary: [SystemError, Recovery Strategy, Error Cascading, Backoff Strategy, Poisoned Agent State]
priority: required
reading_order: 7
---

# Error Handling

Status: **Current shared error types with Future recovery/escalation design** as
of 2026-07-26. The type hierarchy is source-backed; unless explicitly marked
Current, recovery tables and escalation flows below are target policy rather
than implemented automation.

## Design Principle

Current package boundaries prefer typed domain errors and coded protocol
errors. Some adapter and internal failures still carry strings. The target
policy is that every operational error has a defined recovery or terminal
path; the repository does not claim a durable trace or automated human
escalation for every failure.

```
Error Occurs
    │
    ├── Handled → Recovery action → Resumed
    │
    └── Unhandled → Logged → Event published → Escalated or Terminated
```

## Error Type Hierarchy

```
SystemError
 ├── Task
 │    ├── DependencyFailed
 │    ├── Cancelled
 │    ├── BudgetExceeded
 │    ├── InvalidState
 │    ├── RetryExhausted
 │    ├── ValidationFailed
 │    └── Timeout
 ├── Agent
 │    ├── SpawnFailed
 │    ├── MailboxFull
 │    ├── CapabilityViolation
 │    ├── UnexpectedTermination
 │    └── MailboxTimeout
 ├── Repository
 │    ├── SnapshotStale
 │    ├── FileNotFound
 │    ├── InvalidPath
 │    ├── Io
 │    ├── WriteDenied
 │    ├── MergeConflict
 │    ├── RollbackFailed
 │    ├── CorruptBlob / CorruptTree
 │    └── SemanticConflict
 ├── Build
 │    ├── Compilation
 │    ├── TestFailure
 │    ├── LintViolation
 │    └── SecurityPolicy
 ├── LLM
 │    ├── Timeout
 │    ├── TokenLimit
 │    ├── ProviderError
 │    ├── InvalidResponse
 │    ├── ContextOverflow
 │    └── RateLimited
 ├── Consistency
 │    ├── DeadlockDetected
 │    ├── LockConflict
 │    ├── LockTimeout
 │    └── SnapshotStale
 ├── Capability
 │    ├── InsufficientPermissions
 │    ├── ResourceOutOfScope
 │    └── ActionDenied
 ├── Resource
 │    ├── TokenBudgetExceeded
 │    ├── ConcurrencyLimitReached
 │    ├── DiskQuotaExceeded
 │    └── MemoryQuotaExceeded
 ├── Timeout { operation, duration }
 └── Internal(String)
```

## Error Propagation Pattern

```
LLM Layer                Agent Layer              System Layer
─────────                ──────────              ────────────
                         
LLMError::Timeout         Agent catches            Event published
                          → retry logic            → Coordinator notified
                          → if exhausted:
                            AgentError             → TaskFailed event
                                                   → Scheduler re-queues
                                                   → or escalates to human

LLMError::ProviderError   Agent catches            Event published
                          → escalate model tier    → Rate limit applied
                          → retry with backup      → Model router switches
                            provider               → Circuit breaker?

RepoError::MergeConflict  Agent cannot handle      Event published
                          → returns error          → Coordinator:
                                                    1. Conflict analysis
                                                    2. Auto-merge attempt
                                                    3. Reject or re-queue
```

### Component-Level Rules

1. **LLM adapter** — Never panics. All LLM errors (timeout, rate limit, invalid response) are typed and returned. Agent decides retry strategy.

2. **Repository** — Never panics. All I/O errors are typed. Capability violations are errors, not panics.

3. **Scheduler** — Never panics. Invalid task states, deadlocks, and resource exhaustion are all handled errors.

4. **Agent runtime** — Agent crashes (panic) are caught by the runtime. The agent is terminated, an `AgentFailed(UnexpectedTermination)` event is published, and the runtime continues.

5. **Event bus** — Subscriber failures do not affect runtime correctness.
   Slow daemon consumers are isolated in connection-owned tasks; broadcast
   lag is repaired from retained journal cursors or terminated with an
   explicit snapshot-resynchronization gap.

### Daemon Client Errors

`kxai-client::ClientError` keeps connection, endpoint-file, daemon, event-gap,
frame-size, JSON/I/O, and protocol-invariant failures distinct. Discovery
reports malformed or unreadable project/user endpoint records alongside
candidate connection failures. A future endpoint schema produces
`UnsupportedEndpointVersion` instead of being interpreted as a current
record.

`ClientError::ProtocolViolation` contains actionable invariants:

- `ResponseIdMismatch`, `ChatDeltaIdMismatch`, and
  `SubscriptionIdMismatch`;
- `UnexpectedFrame` when a response or subscription frame has the wrong
  shape;
- `UnsupportedProtocolVersion`;
- `MissingResult` and `InvalidResult` for typed RPC result failures.

On the current single-flight connection model, these are terminal errors for
the operation. The client never discards an unexpected frame and waits for a
later match. `ConnectionClosed` means EOF arrived before a required response;
`FrameTooLarge` is raised before allocating the declared body.

`ClientError::EventGap` is not an ordinary transport retry. The consumer must
refresh its task/status snapshots and resume from `gap.next_cursor`.
`EventStream::checkpoint()` and `reconnect()` are for ordinary disconnects,
where the next undelivered cursor is still meaningful.

## TUI and chat backpressure

Chat event and stream channels are bounded contracts, not best-effort
unbounded logs. Async producers await capacity so backpressure stays local to
the owned chat task. Provider parsers that cannot await use
`try_send_stream_delta`: a full 64-item stream is
`ChatStreamSaturated`, while a closed presentation receiver is ignored because
the final provider/RPC response remains authoritative.

TUI daemon command/result and shell-input queue failures are converted to
visible connection/chat status. Dropping a daemon, connection, compaction,
agent-turn, or shell owner cancels or joins its work; a detached task is not a
recovery strategy. The GUI EventFrame path is the documented Phase 11
exception until its reducer/gateway refactor.

TUI session persistence rejects unsupported future versions and malformed
non-empty records. A committed partial multi-file transaction is replayed
idempotently at startup; an uncommitted staging directory is removed. Legacy
format migration writes version 1 only after successful decoding, so an error
does not silently discard the source history.

## Recovery Strategies

```rust
enum RecoveryStrategy {
    /// Retry the same operation with same parameters
    RetrySame { max_attempts: u8, backoff: BackoffStrategy },

    /// Retry with escalated model tier
    RetryEscalateModel { max_attempts: u8 },

    /// Retry with expanded context (add error details)
    RetryWithContext { extra_info: String },

    /// Rollback and restart from snapshot
    RollbackAndRetry { snapshot: SnapshotId },

    /// Cancel this task and all dependents
    CancelCascade,

    /// Escalate to human operator
    EscalateToHuman { reason: String },

    /// Wait for resource and retry
    WaitAndRetry { duration: Duration },
}

enum BackoffStrategy {
    Fixed(Duration),
    Linear { initial: Duration, step: Duration },
    Exponential { initial: Duration, factor: f64, max: Duration },
    ExponentialWithJitter { initial: Duration, factor: f64, max: Duration, jitter: f64 },
}
```

### Error-to-Recovery Mapping

| Error | Default Recovery | Escalation |
|-------|-----------------|------------|
| LLMError::Timeout | RetrySame (exponential backoff, 3 attempts) | Escalate model tier |
| LLMError::RateLimited | RetrySame (exponential+jitter, follow Retry-After) | Switch provider |
| LLMError::InvalidResponse | RetryWithContext (add raw output as error info) | Escalate model tier |
| LLMError::TokenLimit | RetryWithContext (reduce context, request less output) | Escalate to powerful model |
| RepoError::SnapshotStale | RollbackAndRetry (rebase on latest) | EscalateToHuman (if >3 retries) |
| RepoError::MergeConflict | Auto-merge attempt → RollbackAndRetry | EscalateToHuman |
| RepoError::SemanticConflict | CancelCascade (affected tasks) | Coordinator review |
| BuildError::Compilation | RetryWithContext (pass compiler errors) | Escalate model tier |
| TaskError::BudgetExceeded | RetryWithContext (tighten budget? or not?) | EscalateToHuman |
| AgentError::MailboxFull | WaitAndRetry (backpressure relief) | Terminate agent |
| ConsistencyError::Deadlock | RollbackAndRetry (lower priority task) | EscalateToHuman |
| CapabilityViolation | Immediate escalation (security) | Terminate agent |
| ResourceError::TokenBudgetExceeded | WaitAndRetry (next budget window) | EscalateToHuman |
| Internal(String) | Always escalate (bug) | Log + terminate |

## Edge Case: Error Cascading

When a task fails, its dependents must be handled:

```
Task A fails (BuildError::Compilation)
  ├── Task B (depends on A)
  │    └── Check: Is B's dependency on A strict?
  │         ├── Strict → B is Cancelled (can't proceed)
  │         └── Relaxed → B can proceed on old A's state
  ├── Task C (depends on B transitively via A)
  │    └── Cancelled (transitive strict dependency)
  └── Coordinator action:
       ├── Log failure with full causal chain
       ├── Notify affected domain leads
       ├── If A is retryable → queue retry
       └── If A exhausted → human escalation
```

### Cascade Rules

```rust
fn handle_task_failure(failed_task: &Task, graph: &TaskGraph) {
    for dependent in graph.dependents_of(failed_task.id) {
        match dependent.dependency_semantics {
            DependencyKind::Strict => {
                // This dependent cannot proceed without the failed task
                dependent.transition_to(TaskState::Cancelled);
                publish(TaskFailed(dependent.id, TaskError::DependencyFailed {
                    task_id: failed_task.id,
                    reason: format!("dependency {} failed: {}", ...),
                }));
            }
            DependencyKind::Weak => {
                // This dependent uses old state; flag for potential refresh
                dependent.flag_dependency_stale(failed_task.id);
                // Continue execution but context freshness is best-effort
            }
            DependencyKind::Ordering => {
                // Only ordering constraint, no data dependency
                // Continue normally
            }
        }
    }
}
```

## CLI boundary

`kxai` converts failures to one of five non-success categories at the
presentation boundary:

| Exit | Category | Boundary rule |
|---:|---|---|
| 1 | internal | invariant, malformed typed result, uncategorized legacy RPC, or local I/O bug |
| 2 | invalid input | parser/ID/path/config validation or coded invalid/not-found RPC |
| 3 | unavailable | connect/disconnect, event retention gap, closed task stream, or timeout |
| 4 | unsupported | deliberately absent operation such as agent inspection |
| 5 | operation failed | task failure or coded conflict/permission/provider rejection |

Status `0` is reserved for completed operations and documented valid no-ops.
Command handlers return `CliError`; `main` prints it once to stderr and returns
the mapped status. Structured stdout is therefore not contaminated by errors.

`DaemonClient` retains optional `ProtocolErrorCode` in `ClientError::Daemon`.
The CLI gateway maps known codes and treats uncoded legacy daemon errors as
internal because guessing from message text is unstable. Event gaps are
unavailable/resynchronization failures, not internal bugs. A task terminal
failure is rendered, then returned as `OperationFailed` rather than successful
completion.

## Logging Conventions

Every error log entry must include:

```
[timestamp] [severity] [component] [error_code] [message] {structured_context}

Example:
[10:20:01] [ERROR] [llm.adapter] [LLM_TIMEOUT] OpenAI call timed out
  { model: "gpt-4o", duration_ms: 65000, timeout_ms: 60000, retry_count: 0,
    task_id: "task_abc123", agent_id: "worker-42" }
```

Severity levels:
- `ERROR` — Task/agent failure, non-recoverable without intervention
- `WARN` — Transient failure, auto-recovered (retry succeeded)
- `INFO` — System events, state transitions
- `DEBUG` — Detailed trace information
- `TRACE` — Per-event hop tracking

## Edge Case: Poisoned Agent State

If an agent enters an invalid internal state (corrupted memory, contradictory reasoning, detected hallucination):

```
Detection:
  - Validation pipeline catches
  - Semantic consistency check fails
  - Coordinator heuristic: "same task failed 3 times with escalating models"

Handling:
  1. AgentError::UnexpectedTermination
  2. Agent snapshot destroyed
  3. Task retry with:
     a. Fresh agent instance (new context)
     b. Locked: use different model provider
     c. Increased context scope (add failure history)
  4. If still failing: EscalateToHuman
```

## Edge Case: Split-Brain (Distributed Mode)

In distributed mode, if two coordinators believe they are the leader:

```
Detection:
  - Heartbeat timeout + lock acquisition failure
  - Conflicting commit proposals with parent snapshot mismatch

Handling:
  1. Both coordinators detect the conflict
  2. Tie-break using Raft-style term numbers
  3. Loser coordinator rolls back all uncommitted work
  4. Event log replayed from last consistent checkpoint
  5. Human notification sent
```
