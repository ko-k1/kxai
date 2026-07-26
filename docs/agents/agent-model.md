---
title: Agent Model
tags: [agents, lifecycle, actors, capabilities]
related: [../architecture/architecture.md, ../core/event-system.md, ../core/security-model.md, ../core/workflow.md]
glossary: [Agent, Actor, Mailbox, Capability, Root Coordinator, Domain Lead, Worker, Lifecycle, Suspension]
priority: required
reading_order: 3
---

# Agent Model

Status: **Future general-agent design with a limited Current code-worker and
coordinator subset** as of 2026-07-26.

> **⚠️ Aspirational design document.** The full agent hierarchy (Coordinator, Domain Lead),
> lifecycle FSM with 8 states, and suspension mechanism described here are **not yet implemented**.
> Current reality: `CodeWorkerAgent` executes validated one-writable-file code
> tasks through an injected `SamplingBackend`, while `CoordinatorAgent`
> decomposes multi-file code tasks and reconciles children from runtime
> snapshots. Neither behavior implements the planned general hierarchy.
> See [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Core Definition

An agent is a **stateful, event-driven actor** with scoped capabilities and an isolated execution context. The LLM is one component of an agent, not the agent itself.

```
Agent
 ├── planner (task decomposition)
 ├── memory (working/episodic/semantic)
 ├── policy (behavior rules)
 ├── tools (capabilities)
 ├── permissions (scope)
 └── llm backend (inference engine)
```

```rust
struct Agent {
    id: AgentId,
    role: Role,
    capabilities: Vec<Capability>,
    state: AgentState,
    mailbox: Mailbox,
    memory: MemoryStore,
}
```

## Agent ≠ LLM

This is the most important distinction in the system. The LLM is a replaceable inference backend, not the agent itself. An agent is a runtime entity that:

- Maintains state across invocations
- Has a mailbox for receiving messages
- Has policies that govern behavior
- Has scoped permissions and capabilities
- Can operate without an LLM (deterministic fallback)

This separation means:
- You can swap LLM providers without changing agent logic
- Agents can fall back to rule-based behavior when AI is unnecessary
- Multiple LLMs can coexist in the same system for different tasks

## Agent Hierarchy

```
Root Coordinator
 ├── Domain Lead (long-lived, context holder)
 │    └── Worker (ephemeral, single-task)
 └── ...
```

### Root Coordinator
- System-wide planning and resource allocation
- Maintains global knowledge context
- Spawns domain leads as needed
- Handles cross-domain conflict resolution

### Domain Lead
- Owns domain context (e.g., "backend conventions")
- Long-lived (project session duration)
- Spawns workers for individual tasks
- Validates worker output before promotion
- Peer-to-peer communication with other leads

### Worker
- Ephemeral (single task, then destroyed)
- Fresh context per invocation
- Operates on isolated snapshot
- Reports results and is discarded
- Can communicate with sibling workers via event bus

## Agent Lifecycle

```
                    ┌─────────────┐
                    │   Spawned   │ Event match or coordinator decision
                    └──────┬──────┘
                           │
                    ┌──────▼──────┐
                    │  Assembling │ Context assembly + repository snapshot
                    └──────┬──────┘
                           │
                    ┌──────▼──────┐
              ┌─────│  Executing  │ Agent processes task (LLM invoked if needed)
              │     └──────┬──────┘
              │            │
              │     ┌──────▼──────┐
              │     │ Suspended   │ Paused: resource contention, human review,
              │     └──────┬──────┘ dependency wait, or budget hold
              │            │ (resume)
              │            │
              │            ▼
              │     ┌──────────────┐
              │     │  Validating  │ AST → TypeCheck → Lint → Security → Tests
              │     └──────┬───────┘
              │            │
              │     ┌──────┴────────┐
              │     │               │
              │     ▼               ▼
              │  ┌────────┐  ┌───────────┐
              │  │ Passing │  │  Failing  │
              │  └───┬────┘  └─────┬─────┘
              │      │             │
              │      ▼             ▼
              │  ┌────────┐ ┌──────────────┐
              │  │ Merged │ │ Retry (if <  │──→ back to Executing
              │  └────────┘ │ max retries) │
              │            └──────┬───────┘
              │                   │ (exhausted)
              │                   ▼
              │            ┌──────────────┐
              │            │RetryExhausted│
              │            └──────┬───────┘
              │                   │
              └── all paths ──────┤
                                  ▼
                            ┌──────────┐
                            │ Destroyed│ Resources freed, event logged
                            └──────────┘
```

### Suspension

Agents can be suspended (not killed). Suspension preserves the agent's state and snapshot but pauses execution.

```
Suspension triggers:
  - Resource contention (another agent needs a locked resource)
  - Human review requested (task requires approval)
  - Dependency blocked (upstream task not yet complete)
  - Budget hold (token budget for this period exhausted)
  - Coordinator preemption (higher priority task needs the worker slot)

Resume triggers:
  - Resource released (lock acquired after wait)
  - Human approves (review completed)
  - Dependency resolved (upstream task completed)
  - Budget refreshed (new token allocation period)

Suspension rules:
  - Suspended agents retain their snapshot (no freshness guarantee)
  - Suspended agents' locks are released (must re-acquire on resume)
  - Suspension time counts toward task deadline
  - Max suspension duration: configurable (default: 5 minutes)
  - After max suspension: task is cancelled, agent destroyed
```

## Spawn Conditions

Agents should not be spawned indiscriminately. The system evaluates:

- **Complexity score** — Is this task complex enough to need AI?
- **Estimated file impact** — How many files will be touched?
- **Dependency count** — How many modules depend on this change?
- **Parallelizability** — Can this run concurrently with other tasks?

Spawn only when the deterministic pipeline cannot resolve the task.

## Capability Security

Every agent has a scoped capability set that governs what files and operations it can access.

```rust
struct Capability {
    resource: ResourcePattern,  // e.g., "api/*", "db/**"
    actions: Vec<Action>,        // e.g., Read, Write, Delete
}
```

Example capability assignments:

```
Test Agent:
  can: tests/*, benchmark/*
  readonly: src/*

Backend Worker:
  can: api/src/*, db/migrations/*
  readonly: docs/*

Reviewer Agent:
  can: any (readonly)
```

This prevents runaway modifications, accidental deletion, prompt injection, and bad refactors.

## Communication Model

Agents communicate via **message passing** over the **event bus**. Direct point-to-point coupling is minimized.

```rust
enum Message {
    TaskRequest(Task),
    TaskResult(Result),
    CapabilityRequest(Capability),
    LockRequest(ResourceId),
    Event(Event),
}
```

### Communication Rules
- Agents never share mutable state
- All communication is asynchronous
- Messages have bounded size limits
- Peer-to-peer communication is allowed within the same domain
- Cross-domain communication goes through domain leads
- All messages are logged for audit/replay

## Concurrency Model

- Shared state must be minimized
- Agents operate on isolated snapshots
- Optimistic concurrency for most operations
- Semantic locks for critical resources (trait definitions, public API schemas)
- Lease locks with timeout to prevent deadlocks
- Deadlock detection with rollback and retry

## Agent Types (Built-in)

| Agent | Role | Lifespan |
|-------|------|----------|
| Coordinator | System orchestration | Permanent |
| Backend Lead | Backend domain ownership | Session |
| Frontend Lead | Frontend domain ownership | Session |
| Infra Lead | Infrastructure domain ownership | Session |
| QA Lead | Quality and testing ownership | Session |
| Worker | Single task execution | Ephemeral |
| Reviewer | Code review | Ephemeral |
| Planner | Task decomposition | Ephemeral |

---

## Decision Rules

```
IF event matches agent_type.subscription THEN
    IF spawn_conditions_met(complexity, impact, dependencies) THEN
        agent = spawn(agent_type, task)
        agent.assign_capabilities(task.scope)
        agent.assemble_context(memory_hierarchy)
        agent.execute()
    ELSE
        task.queue_for_later()
    END IF
END IF

IF agent fails validation AND agent.retries_remaining > 0 THEN
    agent.state = Retry
    agent.escalate_model_tier()
    agent.retries_remaining -= 1
    agent.reassemble_context_with_errors()
    agent.execute()
ELSE IF agent fails validation THEN
    agent.state = RetryExhausted
    escalate_to_human(agent.task, agent.error_history)
END IF
```

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | The hierarchy and event bus agents operate on |
| [Event System](../core/event-system.md) | Message types and event bus for agent communication |
| [Security Model](../core/security-model.md) | Capability enforcement and sandbox isolation |
| [Workflow](../core/workflow.md) | How agents participate in the end-to-end flow |
| [Glossary](../glossary.md) | Agent-related terminology |
| [ADR-0002](../adr/0002-actor-model.md) | Decision record for actor model |
