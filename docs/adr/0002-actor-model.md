---
title: ADR-0002: Actor Model for Agents
tags: [adr, decision, actor-model, agents]
related: [../architecture/architecture.md, 0001-event-driven-runtime.md, ../agents/agent-model.md]
glossary: [Actor Model, Agent, Mailbox, Supervision Tree, Dead Letter Queue]
priority: required
reading_order: 3
---

# ADR-0002: Actor Model for Agents

Status: **Current — accepted decision (Phase 1)** as of 2026-09-21.

**Date:** 2026-05-11

## Context

We needed a unit of computation that maps cleanly to both the AI agent concept and the runtime's isolation requirements. Options included: microservices (too heavy for ephemeral workers), coroutines (no isolation), threads (no message passing culture), and actor model.

## Decision

Model every agent as an **actor** — an isolated computation unit with:
- Private state (never shared)
- A mailbox for incoming messages
- Capability-scoped access to resources
- Asynchronous message-driven execution
- Ephemeral or long-lived lifecycle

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

## Rationale

- Actors directly represent the "AI = Stateful Actor" design principle
- Isolated state prevents the shared-memory race conditions that plague AI multi-agent systems
- Mailbox-based communication forces async message passing (never blocking)
- Actors map cleanly to Tokio tasks — one agent = one task
- The hierarchy (Root → Lead → Worker) is naturally modeled as actor supervision trees
- Dead letter queues provide natural error handling for failed agents

## Consequences

- Positive: Message passing culture prevents shared mutable state bugs
- Positive: Actor isolation maps to Rust's ownership model
- Positive: Supervision trees handle agent failure naturally
- Positive: Location-transparent — actors can migrate to other processes later
- Negative: Actor model requires explicit timeout handling for all messages
- Negative: Debugging message flows is harder than debugging synchronous code
- Mitigation: Structured tracing (see ADR-0001 for the observation model)

## Implementation

Phase 1: Hand-rolled actors on Tokio channels
Phase 2: Consider ractor or Actix if patterns stabilize

## Related documents

- [Architecture](../architecture/architecture.md)
- [ADR-0001: Event-Driven Runtime](0001-event-driven-runtime.md)
- [Agent Model](../agents/agent-model.md)
