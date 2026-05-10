# Agent Model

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
1. Spawn Trigger
   ─ Event matches agent's subscription
   ─ Coordinator decides to spawn

2. Context Assembly
   ─ Relevant memory layers assembled
   ─ Repository snapshot created
   ─ Task context injected

3. Execution
   ─ Agent receives context
   ─ LLM invoked (if needed)
   ─ Actions produced

4. Validation
   ─ AST check
   ─ Typecheck
   ─ Lint
   ─ Security policy
   ─ Tests

5. Completion
   ─ On success: commit proposal → merge
   ─ On failure: retry or escalate
   ─ Agent destroyed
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
