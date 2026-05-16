---
title: ADR-0001: Event-Driven Runtime
tags: [adr, decision, event-driven, architecture]
related: [../architecture/architecture.md, ../core/event-system.md]
glossary: [Event-Driven Architecture, Event Bus, Event Sourcing, Append-Only Log]
priority: required
reading_order: 3
---

# ADR-0001: Event-Driven Runtime

**Status:** Accepted (Phase 1)
**Date:** 2026-05-11

## Context

The system needs a communication model for coordinating multiple AI agents. The alternatives were request/response (RPC), shared state, and event-driven.

Request/response creates tight coupling — every agent must know who to call and wait for responses. Shared state leads to the exact problems we're trying to solve in AI systems: context pollution, race conditions, and non-deterministic behavior.

## Decision

Use an **event-driven architecture** with a publish/subscribe event bus. All agent communication happens through events. No agent calls another agent directly.

## Rationale

- Agents react to events rather than being orchestrated by a central controller, enabling natural parallelism
- New agent types can subscribe to existing events without modifying any publisher
- The append-only event log provides full auditability, replay, and rollback
- Loose coupling means agents can fail and be replaced without affecting the system
- Event sourcing aligns with the "system-first, AI-assisted" philosophy — the deterministic event bus runs the show, AI agents are subscribers

## Consequences

- Positive: Natural parallelism, loose coupling, full audit trail, easy replay/rollback
- Positive: Agents can be added/removed without system changes
- Negative: Eventual consistency is harder to reason about than RPC
- Negative: Debugging event flows requires tracing tools
- Mitigation: Hierarchical event channels (domain-scoped) + bounded delivery guarantees

## Implementation

Phase 1: Tokio broadcast/mpsc channels (single process)
Phase 2: NATS JetStream (distributed)
