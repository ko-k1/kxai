---
title: Event System
tags: [events, communication, bus, sourcing, errors]
related: [../architecture/architecture.md, ../agents/agent-model.md, ../core/scheduler.md, ../operations/observability.md, ../quality/error-handling.md]
glossary: [Event, Event Bus, Event Sourcing, Append-Only Log, Subscription, Reasoning Log, SystemError]
priority: required
reading_order: 4
---

# Event System

## Design Principle

kxai publishes events for observation and interactive clients. Runtime
correctness uses reliable commands, worker outcomes, and runtime snapshots; it
does not assume Tokio broadcast delivery is lossless.

## Error Type Definition

Events carry typed errors. The full error hierarchy:

```rust
/// Top-level system error type
enum SystemError {
    // Task execution errors
    Task(TaskError),

    // Agent lifecycle errors
    Agent(AgentError),

    // Repository / source control errors
    Repository(RepoError),

    // Build and validation errors
    Build(BuildError),

    // LLM invocation errors
    LLM(LLMError),

    // Consistency / locking errors
    Consistency(ConsistencyError),

    // Capability violations
    Capability(CapabilityViolation),

    // Resource exhaustion
    Resource(ResourceError),

    // Timeout (catches all timed-out operations)
    Timeout { operation: &'static str, duration: Duration },

    // Internal system error (bugs, invariants)
    Internal(String),
}

enum TaskError {
    DependencyFailed { task_id: TaskId, reason: String },
    Cancelled { task_id: TaskId },
    BudgetExceeded { kind: BudgetKind, limit: u64, actual: u64 },
    InvalidState { expected: TaskState, actual: TaskState },
    RetryExhausted { attempts: u8, last_error: Box<SystemError> },
    ValidationFailed { reasons: Vec<String>, is_fatal: bool },
    Timeout(Duration),
}

enum AgentError {
    SpawnFailed(String),
    MailboxFull { agent_id: AgentId, dropped_messages: u64 },
    CapabilityViolation(CapabilityViolation),
    UnexpectedTermination { agent_id: AgentId, exit_code: i32 },
    MailboxTimeout { agent_id: AgentId, waited: Duration },
}

enum RepoError {
    SnapshotStale { snapshot_id: SnapshotId, current_head: CommitId },
    FileNotFound(PathBuf),
    WriteDenied { path: PathBuf, agent: AgentId, capability: Capability },
    MergeConflict { path: PathBuf, details: String },
    RollbackFailed { snapshot: SnapshotId, reason: String },
    SemanticConflict { affected_traits: Vec<TraitId>, impacted_agents: Vec<AgentId> },
}

enum BuildError {
    Compilation { target: String, errors: Vec<CompileError> },
    TestFailure { test: String, output: String },
    LintViolation { file: PathBuf, violations: Vec<LintViolation> },
    SecurityPolicy { file: PathBuf, policy: String },
}

enum LLMError {
    Timeout { model: String, duration: Duration },
    TokenLimit { requested: u64, max: u64 },
    ProviderError { provider: String, status_code: u16, message: String },
    InvalidResponse { reason: String, raw_output: String },
    ContextOverflow { tokens: u64, limit: u64 },
    RateLimited { retry_after: Duration },
}

enum ConsistencyError {
    DeadlockDetected { agents: Vec<AgentId>, resources: Vec<ResourceId> },
    LockConflict { resource: ResourceId, held_by: AgentId, requested_by: AgentId },
    LockTimeout { resource: ResourceId, holder: AgentId, duration: Duration },
    SnapshotStale { expected: SnapshotId, actual: SnapshotId },
}

enum CapabilityViolation {
    InsufficientPermissions { agent: AgentId, required: Capability, actual: Vec<Capability> },
    ResourceOutOfScope { agent: AgentId, path: PathBuf, task_scope: Vec<PathBuf> },
    ActionDenied { agent: AgentId, action: Action, resource: String },
}

enum ResourceError {
    TokenBudgetExceeded { budget: u64, consumed: u64 },
    ConcurrencyLimitReached { limit: u64, domain: String },
    DiskQuotaExceeded { path: PathBuf, quota: u64 },
    MemoryQuotaExceeded { agent: AgentId, quota: u64 },
}
```

## Core Event Types (with Error types resolved)

```rust
enum Event {
    // Task lifecycle
    TaskCreated(TaskId),
    TaskStarted(TaskId),
    TaskCompleted(TaskId, Result<(), SystemError>),
    TaskFailed(TaskId, SystemError),
    TaskBlocked(TaskId, Vec<TaskId>),

    // Agent lifecycle
    AgentSpawned(AgentId),
    AgentReady(AgentId),
    AgentCompleted(AgentId),
    AgentFailed(AgentId, AgentError),

    // Repository events
    SnapshotCreated(RepoSnapshot),
    ChangeProposed(ChangeProposal),
    CommitAccepted{ id: CommitId, agent: AgentId },
    CommitRejected{ id: CommitId, error: RepoError },
    RollbackInitiated(RepoSnapshot),

    // Build and validation
    BuildStarted(String),
    BuildFailed(String, BuildError),
    BuildPassed(String),
    TestPassed(String),
    TestFailed(String, BuildError),

    // Semantic events
    SchemaChanged(TraitId),
    InterfaceChanged(InterfaceId),
    OwnershipChanged(ResourceId),

    // System events
    LockAcquired(ResourceId, AgentId),
    LockReleased(ResourceId),
    ConflictDetected(Conflict),
    ResourceWarning(ResourceError),
    Tick,  // Heartbeat
}
```

## Event Bus Architecture

```
Publisher ──► Event Bus ──► Subscribers
                 │
            Subscription
              Manager
                 │
           ┌─────┴─────┐
           ▼           ▼
        Agent A     Agent B
        (handler)  (handler)
```

### Current properties

- **Append before notification** — Each `EventRecord` enters the in-memory
  journal before observation broadcasts are attempted.
- **Monotonic cursor** — Journal entries receive one process-local `u64`
  cursor.
- **Bounded retention** — The default journal retains 4096 records and the
  live broadcast channel retains 256 notifications.
- **Recoverable lag** — Application subscriptions replay from their next
  cursor after broadcast lag and de-duplicate replay/live races.
- **Explicit terminal gap** — If required history has expired, the subscriber
  receives a gap and must refresh task/status snapshots.
- **Observational delivery** — The journal is volatile and bounded. It is not
  an at-least-once durable queue, and task correctness does not depend on it.

## Retained event journal

`EventBus` stores each event in an `EventJournal` before sending live
notifications. The current `InMemoryEventJournal` supports bounded replay,
oldest/next cursor queries, and retained task/agent lookups. It is used for
live diagnostics and reconnect repair, not runtime-state reconstruction,
repository rollback, permanent audit storage, or training-data retention.

```rust
struct EventRecord {
    id: EventId,
    timestamp: DateTime<Utc>,
    agent_id: Option<AgentId>,
    event: Event,
    reasoning: Option<String>,  // Why this event happened
    parent_id: Option<EventId>, // Causality chain
}
```

### Reasoning Log

The AI's reasoning is attached to events, not stored separately:

```json
{
    "agent": "backend-ai",
    "action": "modify_trait",
    "target": "AuthService",
    "reason": "add oauth support",
    "parent_event": "evt_abc123"
}
```

This preserves the full causal chain: **why each change was made, by whom, and what led to it.**

## Subscription model

Core in-process observers can use all, any, exact-variant, task-related,
agent-related, or failure filters. Daemon TCP subscriptions expose all, task,
and agent filters through `SubscribeFilter`. HTTP SSE currently exposes the
all-events stream.

Daemon subscribers send the cursor of the next event they require. Events
racing with journal replay remain in the live receiver and are de-duplicated.
TCP `EventFrame.cursor` and SSE `id` carry the delivered cursor. A terminal
`EventGap` reports the requested cursor, last delivered cursor, oldest
available cursor, and current next cursor.

## Event Schema Evolution

RPC envelopes are versioned, and compatible event-field additions should use
Serde defaults. Individual event variants do not currently carry their own
schema-version field, and the in-memory journal is not a persistence format.

## Implementation

Current single-process shape:
```rust
struct EventNotification {
    cursor: EventCursor,
    record: EventRecord,
}

trait EventJournal {
    async fn append(&self, record: EventRecord) -> Result<EventCursor, EventJournalError>;
    async fn replay(&self, cursor: EventCursor) -> Result<EventReplay, EventJournalError>;
}
```

Possible distributed work (not implemented):
```
NATS JetStream or Redis Streams
- Persistent event log
- Multiple consumer groups
- Exactly-once delivery
- At-least-once delivery
- Stream replay
```

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | How the event bus fits in the system |
| [Agent Model](../agents/agent-model.md) | How agents consume and produce events |
| [Scheduler](../core/scheduler.md) | Event-driven scheduler loop consumes system events |
| [Observability](../operations/observability.md) | Event sourcing as foundation for tracing |
| [Error Handling](../quality/error-handling.md) | Error types that appear in events |
| [Glossary](glossary.md) | Event-related terminology |
| [ADR-0001](adr/0001-event-driven-runtime.md) | Decision record for event-driven architecture |
