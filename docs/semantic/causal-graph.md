---
title: Causal Graph
tags: [semantic-world, causality, provenance, history]
related: [evidence-graph.md, cognitive-transaction.md, ../core/event-system.md]
glossary: [Causal Graph]
priority: recommended
reading_order: 13
---

# Causal Graph

Status: **Partial — design, proposed; five typed edge kinds the runtime writes are built ([what exists today](#what-exists-today), I-055 S3, I-077 S3); the other kinds, interruption, and causal queries are Future** as of 2026-11-26.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Causal Graph records why state or events followed from previous state, actions, observations, decisions, and mutations.

A log answers "what happened". A causal graph additionally represents "what led to it".

## Nodes

Possible nodes:

```text
Observation
Action
Decision
State Change
Task
Agent Result
Failure
User Interaction
Evidence
```

## Edges

Possible relationships:

```text
caused_by
depends_on
observed_after
invalidated_by
derived_from
verified_by
supersedes
triggered_by
```

## Use Cases

- task diagnosis
- failure analysis
- impact analysis
- state reconstruction
- agent handoff
- interruption handling
- provenance
- explaining why a result exists

## Interruption

A user mutation can become a causal node:

```text
User Interaction
      ↓
World Mutation
      ↓
Affected Entity
      ↓
Invalidated Task Assumption
      ↓
Replan
```

## Summary

The Causal Graph complements the event journal by preserving causal relationships needed for reasoning and recovery.

## What exists today

The [event journal](../core/event-system.md) records what happened, in
cursor order, and an event record can name a parent event. Since I-055 S3
the runtime also writes typed edges, `caused_by`, `verified_by`,
`triggered_by`, and `supersedes`, between world versions, tasks, attempts,
evidence, and memory items
([Semantic World](semantic-world.md#what-exists-today)). Since I-077 S3 an
assumption a change made out of date gets `assumption:<task>-a<n>`
`invalidated_by` `world:<v>` when it is invalidated
([cognitive state](cognitive-state.md#what-exists-today)), and since I-078
S3 `invalidated_by` `task:<step>` when another step's staged change did
([semantic handoff](../agents/agent-model.md#built-so-far)).

## Related documents

- [Evidence Graph](evidence-graph.md)
- [Cognitive Transaction](cognitive-transaction.md)
- [Event system](../core/event-system.md)
