# Event System

## Design Principle

kxai is **event-driven by default**. Agents react to events rather than being called directly. This enables loose coupling, natural parallelism, and full observability.

## Core Event Types

```rust
enum Event {
    // Task lifecycle
    TaskCreated(TaskId),
    TaskStarted(TaskId),
    TaskCompleted(TaskId, Result),
    TaskFailed(TaskId, Error),
    TaskBlocked(TaskId, Vec<TaskId>),

    // Agent lifecycle
    AgentSpawned(AgentId),
    AgentReady(AgentId),
    AgentCompleted(AgentId),
    AgentFailed(AgentId, Error),

    // Repository events
    SnapshotCreated(RepoSnapshot),
    ChangeProposed(ChangeProposal),
    CommitAccepted{ id: CommitId, agent: AgentId },
    CommitRejected{ id: CommitId, reason: String },
    RollbackInitiated(RepoSnapshot),

    // Build and validation
    BuildStarted(String),
    BuildFailed(String, Vec<Error>),
    BuildPassed(String),
    TestPassed(String),
    TestFailed(String, Vec<Error>),

    // Semantic events
    SchemaChanged(TraitId),
    InterfaceChanged(InterfaceId),
    OwnershipChanged(ResourceId),

    // System events
    LockAcquired(ResourceId, AgentId),
    LockReleased(ResourceId),
    ConflictDetected(Conflict),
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
