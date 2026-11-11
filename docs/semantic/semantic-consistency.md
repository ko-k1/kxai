---
title: Semantic Consistency
tags: [semantic-world, consistency, versioning, conflict]
related: [world-state.md, cognitive-transaction.md, ../core/consistency-model.md]
priority: recommended
reading_order: 10
---

# Semantic Consistency

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

Consistency defines how authoritative runtime state, semantic state, task execution, and agent cognition remain coherent.

## Single Authority

The runtime is the authority for committed world state.

Agents can propose state transitions but cannot make a proposal authoritative by assertion.

## Versioned State

State changes advance a world version or equivalent snapshot identity.

```text
v40 → v41 → v42
```

Agents and transactions record the version against which they reason.

## Optimistic Cognitive Consistency

An agent may continue reasoning while other agents work.

Before committing:

```text
read version
→ reason
→ validate current version and preconditions
→ commit
```

If invalid:

```text
re-observe
→ re-evaluate
→ rebase/replan
```

## Semantic Consistency

Semantic consistency is not identical to byte-level consistency.

The system must preserve distinctions between:

```text
fact
observation
claim
hypothesis
assumption
unknown
```

## Conflict

Conflicting evidence should produce an explicit conflict state rather than silent last-write-wins semantics for semantic claims.

## Interruption

A world mutation should trigger dependency-aware invalidation rather than globally stopping all work.

## Summary

Consistency is the contract that prevents probabilistic cognition from silently becoming authoritative system state.

## What exists today

Byte-level optimistic consistency is current: a worker's proposal carries
each file's original content hash, and a commit fails when the base changed
meanwhile ([consistency model](../core/consistency-model.md)). There is no
world version, semantic conflict state, or dependency-aware invalidation.

## Related documents

- [World State](world-state.md)
- [Cognitive Transaction](cognitive-transaction.md)
- [Consistency model (current)](../core/consistency-model.md)
- [Semantic World](semantic-world.md)
