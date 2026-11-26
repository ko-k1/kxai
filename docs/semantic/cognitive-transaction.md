---
title: Cognitive Transaction
tags: [semantic-world, transaction, optimistic-concurrency]
related: [semantic-consistency.md, world-state.md, causal-graph.md, ../core/workflow.md]
glossary: [Cognitive Transaction]
priority: recommended
reading_order: 11
---

# Cognitive Transaction

Status: **Partial — design, proposed; a commit-time check over the definitions a change touched is built ([what exists today](#what-exists-today), I-055 S4); preconditions on evidence, assumptions, and capabilities are Future** as of 2026-11-27.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

A Cognitive Transaction protects reasoning from becoming invalid while the world changes.

## Model

```text
Read State
   ↓
Reason
   ↓
Generate Intent
   ↓
Validate Version / Preconditions
   ↓
Commit
```

If validation fails:

```text
Version mismatch
      ↓
Re-observe
      ↓
Re-evaluate
      ↓
Commit or Replan
```

## Optimistic Cognition

Agents may reason optimistically against a stable world snapshot, but commit must validate that the assumptions remain valid.

## Preconditions

A cognitive transaction can carry:

```text
world_version
entity_versions
required_evidence
assumptions
dependencies
capability requirements
authorization
```

## World Mutation

When a human interaction or another agent mutates the world:

```text
World v100
   ↓
User mutation
   ↓
World v101
```

the runtime identifies transactions whose assumptions or dependencies are affected.

## Outcomes

```text
Commit
Rebase
Retry Observation
Suspend
Invalidate
Replan
```

`Retry` should not be the default for unknown failures. The system should first determine whether the underlying state changed or the hypothesis was wrong.

## Summary

Cognitive transactions are the consistency boundary between probabilistic reasoning and deterministic world state.

## What exists today

The closest current mechanism is the task [workflow](../core/workflow.md):
a worker reasons against its private overlay, and its proposal is validated
and committed only if the files it read are unchanged. Since I-055 S4, when a
file it wrote moved on, the workflow merges it only if no definition the
change touched also changed since the task read it; otherwise the attempt
runs again on the current file (the `entities` check,
[Semantic World](semantic-world.md#what-exists-today)). It checks
definitions, not assumptions or evidence.

## Related documents

- [Semantic Consistency](semantic-consistency.md)
- [World State](world-state.md)
- [Causal Graph](causal-graph.md)
- [Workflow](../core/workflow.md)
