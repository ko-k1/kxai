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

kxai is **event-driven by default**. Agents react to events rather than being called directly. This enables loose coupling, natural parallelism, and full observability.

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

### Properties

- **Publish/subscribe** — Publishers don't know who subscribes
- **At-least-once delivery** — Events are not lost
- **Ordered per channel** — Events on the same channel maintain order
- **Bounded channels** — Backpressure to prevent runaway event floods

## Event Sourcing

Every event is written to an **append-only log** before being processed. This enables:

- **Replay** — Reconstruct system state from any point in time
- **Rollback** — Undo changes by replaying events up to a checkpoint
- **Audit** — Full history of what each agent did and why
- **Training data** — Event log can seed future model improvements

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

## Subscription Model

Agents subscribe to event patterns rather than specific event types.

```
Worker subscribes to:
  - TaskAssigned(itself)
  - DependencyCompleted (its dependencies)

Domain Lead subscribes to:
  - SchemaChanged (its domain)
  - BuildFailed (its domain)
  - AgentFailed (its workers)

Root subscribes to:
  - All failure events
  - All conflict events
  - Critical system events
```

## Event Schema Evolution

Events must be forward-compatible:

- New fields must be optional
- Event types can be added, never removed
- Deprecated fields are marked but retained
- Each event has a version number

## Implementation

Phase 1 (single-process):
```rust
// Tokio broadcast/mpsc channels
type EventBus = broadcast::Sender<Event>;
type EventStream = broadcast::Receiver<Event>;
```

Phase 2 (distributed):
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
