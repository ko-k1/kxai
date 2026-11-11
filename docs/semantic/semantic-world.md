---
title: Semantic World
tags: [semantic-world, world-model, entities, state, knowledge]
related: [overview.md, semantic-block.md, entity-model.md, world-state.md, cognitive-state.md, context-compiler.md, semantic-consistency.md]
glossary: [Semantic World, Semantic State]
priority: recommended
reading_order: 2
---

# Semantic World

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Semantic World is the shared, structured representation of the environment in which `koteli` operates.

It is the source from which agents, tasks, memory, verification, and context projections derive their understanding. Conversation context is not the world itself; it is a temporary projection of the world.

> Context is a projection of the world, not the world itself.

## Core Model

```text
Raw Data
  ↓
Fragment
  ↓
Semantic Block
  ↓
Entity / Relation
  ↓
State / Evidence / History
  ↓
Semantic World
  ↓
Context Compiler
  ↓
LLM
```

The Semantic World contains structured facts, observations, claims, evidence, unknowns, dependencies, causal history, and current state.

## Goals

- provide a shared semantic reference for multiple agents
- separate persistent knowledge from transient model context
- preserve provenance and scope
- represent uncertainty and unknowns explicitly
- support versioned state and concurrent work
- make agent communication semantic rather than raw-text dependent
- permit deterministic system state and probabilistic AI cognition to coexist

## Non-Goals

The Semantic World is not:

- an LLM prompt
- a transcript of every conversation
- a replacement for the repository
- a guarantee that every stored claim is true
- an unrestricted omniscient view given to every agent

## Semantic State

Useful semantic states include:

```text
UNKNOWN
UNVERIFIED
PARTIAL
VERIFIED
FAILED
CONFLICT
STALE
SUPERSEDED
```

`UNKNOWN` is first-class. Missing evidence must not silently become false or true.

## Evidence

Claims should have an explicit evidence path:

```text
Claim
  ↓
Required Evidence
  ↓
Observation
  ↓
Evidence
  ↓
Verification
  ↓
Semantic State
```

A model assertion is not automatically a verified world fact.

## World State and Cognitive State

The Semantic World contains both:

- World State: authoritative state of the environment/runtime/repository/task system.
- Cognitive State: agent-specific knowledge, beliefs, hypotheses, assumptions, intentions, and commitments.

Cognitive State may be wrong. World State is the system's authoritative state.

## Agent Boundary

Agents should not receive an implicit omniscient world dump. They receive a projection appropriate to:

- task scope
- capabilities
- permissions
- current state
- required evidence
- relevant entities and relations
- known unknowns
- causal dependencies

This projection is produced by the Context Compiler.

## Multi-Agent Semantics

Agents may concurrently inspect and propose changes against the same Semantic World.

The runtime remains authoritative:

```text
LLM → proposal / hypothesis / intent
Runtime → validation / authorization / commit
```

Agent-to-agent communication should carry semantic objects and references rather than requiring raw transcript replay.

## Integrity

Three integrity layers are distinguished:

1. Data Integrity — the underlying data is intact and correctly represented.
2. Semantic Integrity — meaning is preserved when data is interpreted or transferred.
3. Cognitive Integrity — an agent's recognized state remains consistent with the authoritative world.

## Runtime Loop

```text
World
  ↓
Projection
  ↓
Context
  ↓
Cognition
  ↓
Intent
  ↓
Action
  ↓
Observation
  ↓
World
```

The loop is continuous. A task is not considered reliable merely because an LLM produced an answer; the resulting state and evidence must be reconciled with the world.

## Summary

The Semantic World is the persistent semantic layer between raw system state and model context.

```text
Semantic Block
    ↓
Entity
    ↓
Relations / State / Evidence / History
    ↓
Semantic World
    ↓
Context Compiler
    ↓
Cognition
```

## Related documents

- [Semantic architecture overview](overview.md)
- [Semantic Block](semantic-block.md)
- [Entity Model](entity-model.md)
- [World State](world-state.md)
- [Cognitive State](cognitive-state.md)
- [Context Compiler](context-compiler.md)
- [ADR-0010: Semantic World as the architectural direction](../adr/0010-semantic-world-direction.md)
