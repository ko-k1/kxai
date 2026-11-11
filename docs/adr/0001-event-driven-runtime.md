---
title: ADR-0001: Event-Driven Runtime
tags: [adr, decision, event-driven, architecture]
related: [../architecture/architecture.md, ../core/event-system.md]
glossary: [Event-Driven Architecture, Event Bus, Event Sourcing, Append-Only Log]
priority: required
reading_order: 3
---

# ADR-0001: Event-Driven Runtime

Status: **Current — accepted decision; reliability model amended 2026-07-26** as of 2026-09-21.

**Date:** 2026-05-11

## Context

The system needs a communication model for coordinating multiple AI agents. The alternatives were request/response (RPC), shared state, and event-driven.

Request/response creates tight coupling — every agent must know who to call and wait for responses. Shared state leads to the exact problems we're trying to solve in AI systems: context pollution, race conditions, and non-deterministic behavior.

## Decision

Use an **event-driven observation architecture** around an authoritative
single-writer runtime. Runtime commands and worker outcomes use reliable
bounded channels; immutable queries use `RuntimeHandle`; observation events
use a bounded journal plus live broadcast. Agent behavior does not call
another concrete agent directly.

## Rationale

- Observation consumers can subscribe without changing publishers.
- Runtime state transitions remain deterministic when broadcast receivers lag
  or disconnect.
- A bounded cursor journal repairs ordinary reconnect/lag windows and reports
  an explicit gap when it cannot.
- Commands, outcomes, snapshots, and events have separate reliability
  contracts.

## Consequences

- Positive: Presentation and diagnostics stay loosely coupled from runtime
  correctness.
- Positive: Reconnectable clients can replay retained observations by cursor.
- Negative: The journal is volatile and bounded, so it is not a full audit
  trail or a source for rollback/state reconstruction.
- Negative: Consumers must handle lag, terminal gaps, and snapshot resync.
- Mitigation: Typed commands/outcomes and authoritative snapshots define
  correctness; event delivery is explicitly observational.

## Implementation

Current: bounded Tokio mpsc/broadcast channels plus
`InMemoryEventJournal` (single process).

Future: a durable/distributed journal may be introduced behind
`EventJournal`; NATS JetStream is not selected or implemented.

## Related documents

- [Architecture](../architecture/architecture.md)
- [Event system](../core/event-system.md)
