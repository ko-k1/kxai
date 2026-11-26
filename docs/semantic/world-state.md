---
title: World State
tags: [semantic-world, world-state, versioning, authority]
related: [semantic-world.md, cognitive-state.md, cognitive-transaction.md, semantic-consistency.md, ../core/task-system.md, ../core/repository-model.md]
glossary: [World State, World Version]
priority: recommended
reading_order: 5
---

# World State

Status: **Partial — design, proposed; file-level stale impact analysis and a
world version per commit are built ([what exists today](#what-exists-today))** as of 2026-11-26.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

World State is the authoritative representation of what `koteli` currently considers to be true about its controlled environment.

It includes runtime state, repository state, task state, agent state, resource state, and other system-owned state.

## Authority

The runtime, not an LLM, owns authoritative state transitions.

```text
LLM
  ↓
Proposal / Intent
  ↓
Runtime Validation
  ↓
Authorized Transition
  ↓
World State
```

An LLM may claim that a change succeeded, but the world does not change until the system observes and commits the actual result.

## Versioning

World State must be versioned.

```text
World v40
   ↓
mutation
   ↓
World v41
```

Agents reason against a known version or snapshot.

## Observation

World State changes should be grounded in observations:

```text
Action
  ↓
Observation
  ↓
Validation
  ↓
State Transition
```

Tool output, tests, repository inspection, and runtime events can provide observations.

## Staleness

An agent that reasoned against `World v40` cannot blindly commit an intent against `World v41`.

The runtime should detect:

```text
expected_version != current_version
```

and trigger re-observation, rebase, or replanning.

## Impact Analysis

A world mutation does not necessarily invalidate every task.

The runtime should use dependency and causal graphs to determine affected descendants:

```text
World Mutation
     ↓
Impact Analysis
     ├─ unaffected → continue
     ├─ stale → rebase / re-observe
     ├─ invalid → suspend
     └─ affected plan → replan
```

This is preferable to a simple root/child stack.

## Persistence

World State should have durable representations suitable for replay and recovery. Event journals, snapshots, and content-addressed data can provide complementary persistence mechanisms.

## Summary

World State is the system-owned truth against which cognitive state, task progress, and proposed actions are checked.

## What exists today

Authoritative state exists in parts but has no single world version: task
lifecycle state in the [task system](../core/task-system.md), repository
snapshots and content-addressed storage in the
[repository model](../core/repository-model.md), and a cursor-ordered
[event journal](../core/event-system.md) that `kotelid` keeps on disk. The runtime already owns
every transition; models only propose. Since I-055 S2 a single world version
counts every commit, with the entities each changed
([Semantic World](semantic-world.md#what-exists-today)).

Impact analysis exists at file level, for one branch: a task's commit marks
each running task whose worker read a changed file `stale` and tells it to
re-observe ([consistency model](../core/consistency-model.md#current-behavior)).
The code graph's file dependents widen it by two hops: a running task that
read a file naming a changed one is told it may be affected, with the edge,
and one that read a file naming such a dependent, without reading the middle
file, is told more weakly, with the chain. There is no `invalid` or
`affected plan` branch, no impact past two hops, and no symbol-level impact.

## Related documents

- [Semantic World](semantic-world.md)
- [Cognitive State](cognitive-state.md)
- [Cognitive Transaction](cognitive-transaction.md)
- [Task system](../core/task-system.md)
- [Repository model](../core/repository-model.md)
- [Event system](../core/event-system.md)
