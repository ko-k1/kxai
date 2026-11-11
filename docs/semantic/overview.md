---
title: Semantic architecture overview
tags: [semantic-world, architecture, cognition, proposal]
related: [semantic-world.md, context-compiler.md, ../architecture/architecture.md, ../adr/0010-semantic-world-direction.md, ../vision/roadmap.md]
glossary: [Semantic World, Context Compiler]
priority: recommended
reading_order: 1
---

# Semantic architecture overview

Status: **Partial — architecture direction, proposed; built so far: the
syntactic code graph and the worker code map** as of 2026-11-11.

The architectural direction recorded by
[ADR-0010](../adr/0010-semantic-world-direction.md). It extends the current
runtime, described in [Architecture](../architecture/architecture.md), with a
persistent semantic layer between raw system state and model context.

This set contains the proposed semantic/cognitive architecture for `koteli`.

## Principle

> Context is a projection of the world, not the world itself.

The architecture separates:

```text
Interaction
Semantic World
World State
Cognitive State
Context Compiler
Agents
Evidence
Causal History
Cognitive Transactions
Memory
```

## Recommended Reading Order

1. [Semantic World](semantic-world.md)
2. [Semantic Block](semantic-block.md)
3. [Entity Model](entity-model.md)
4. [World State](world-state.md)
5. [Cognitive State](cognitive-state.md)
6. [Context Compiler](context-compiler.md)
7. [Interaction Routing](interaction-routing.md)
8. [State Model](state-model.md)
9. [Semantic Consistency](semantic-consistency.md)
10. [Cognitive Transaction](cognitive-transaction.md)
11. [Evidence Graph](evidence-graph.md)
12. [Causal Graph](causal-graph.md)
13. [Semantic Agent](semantic-agent.md)
14. [Verification Model](verification-model.md)
15. [Semantic Memory](semantic-memory.md)
16. The Semantic World track of the [roadmap](../vision/roadmap.md)

## Relationship

```text
Human
 ↓
Interaction Layer
 ↓
Semantic World
 ├─ World State
 ├─ Entities
 ├─ Semantic Blocks
 ├─ Evidence
 └─ Causal History
 ↓
Context Compiler
 ↓
Cognitive State
 ↓
Agent
 ↓
Intent / Proposal
 ↓
Cognitive Transaction
 ↓
Runtime
 ↓
Observation
 ↓
Semantic World
```

These documents are architectural proposals. Existing implementation-specific behavior remains authoritative until explicitly migrated.

## Architecture

### Architectural Direction

`koteli` is an AI orchestration runtime in which deterministic system responsibilities remain in the runtime and non-deterministic cognition is delegated to AI.

The architecture extends this principle with a Semantic World:

```text
User
 ↓
Interaction Layer
 ↓
Semantic World
 ↓
Context Compiler
 ↓
Agents / Models
 ↓
Intent / Proposal
 ↓
Runtime Validation
 ↓
World Mutation
 ↓
Observation
 ↓
Semantic World
```

### Core Principle

> AI is cognition, not infrastructure.

The runtime owns:

- state
- scheduling
- dependency management
- permissions
- persistence
- evidence
- validation
- eventing
- consistency
- world mutation

Models own interpretation, reasoning, hypothesis generation, planning, and language.

### Semantic World

The Semantic World is the persistent semantic representation of entities, blocks, relations, state, evidence, unknowns, and history.

Context is a projection of this world.

### Context Compiler

The Context Compiler creates task-specific model context from authoritative and semantic state.

It prevents raw conversation history from becoming the implicit system database.

### Interaction Layer

Human input is parsed into an interaction primitive:

```text
Answer
Task
Task Injection
World Mutation
System Command
```

The full orchestrator is invoked only when required.

### Concurrency and Interruption

Tasks are represented as dependency graphs, not only a stack.

A user interaction can be:

- ephemeral
- a new task
- a task injection
- a world mutation

World mutations trigger impact analysis. Affected cognitive transactions are revalidated rather than blindly resumed.

### Existing Runtime

The existing daemon, event system, scheduler, repository model, actor model, and provider-neutral model interfaces remain the execution substrate.

The semantic architecture sits above and connects these mechanisms.

### Consistency

Cognitive transactions read a world version, reason against it, then validate preconditions before commit.

This preserves the boundary between probabilistic cognition and deterministic runtime state.

### Summary

```text
Interaction
   ↓
Semantic World
   ↓
Context Compiler
   ↓
Cognition
   ↓
Intent
   ↓
Runtime
   ↓
Observation
   ↓
Semantic World
```

## What exists today

- The [syntactic code graph](../adr/0007-syntactic-code-graph.md) indexes code
  definitions and call relations, each edge tagged with how it was derived.
- The [worker code map](../adr/0008-graph-projected-worker-context.md) is the
  first compiled context projection: a bounded view of a task's code that
  states what it could not cover.
- The runtime already separates proposal from authority: workers propose
  changes, and the [workflow](../core/workflow.md) validates and commits them
  under [capability checks](../core/security-model.md).
- File-level impact notices: a commit tells running tasks whose worker read
  a changed file, or a file that names one
  ([world state](world-state.md#what-exists-today)).

Nothing else on these pages is built.

## Related documents

- [ADR-0010: Semantic World as the architectural direction](../adr/0010-semantic-world-direction.md)
- [Architecture](../architecture/architecture.md)
- [Semantic World](semantic-world.md)
- [Context Compiler](context-compiler.md)
- [Roadmap](../vision/roadmap.md)
