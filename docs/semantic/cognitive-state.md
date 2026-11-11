---
title: Cognitive State
tags: [semantic-world, cognition, belief, hypothesis]
related: [world-state.md, semantic-agent.md, state-model.md]
glossary: [Cognitive State, Cognitive Integrity]
priority: recommended
reading_order: 6
---

# Cognitive State

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

Cognitive State represents what an agent currently knows, believes, assumes, hypothesizes, intends, and commits to.

It is distinct from authoritative World State.

## Core Distinction

```text
World State
= what the runtime currently knows to be authoritative

Cognitive State
= what an agent currently believes/assumes/infers/intends
```

Cognitive State may be incomplete or wrong.

## Components

A cognitive state may contain:

```text
Observed
Known
Unknown
Assumption
Hypothesis
Belief
Plan
Intent
Commitment
Uncertainty
```

## Epistemic Discipline

The system should preserve the distinction between:

```text
observed fact
inferred fact
hypothesis
assumption
unknown
```

This reduces false certainty and makes verification targeted.

## Cognitive Integrity

Cognitive Integrity is the degree to which an agent's recognized world remains consistent with authoritative World State.

A change in World State may make a previously valid cognitive state stale.

## Lifecycle

```text
Observe
  ↓
Understand
  ↓
Hypothesize
  ↓
Reason
  ↓
Intent
  ↓
Act
  ↓
Observe
  ↓
Verify
  ↓
Update
  ↓
Rethink
```

## Interruption

An interaction does not necessarily destroy cognitive state.

A conversation can be ephemeral while the long-running task continues.

```text
Task A
  │
  ├── Ephemeral Interaction → Answer
  │
  └── continue
```

If the interaction mutates World State, affected cognitive states are revalidated.

## Summary

Cognitive State is agent-local cognition grounded against a shared, versioned world.

## Related documents

- [World State](world-state.md)
- [Semantic Agent](semantic-agent.md)
- [State Model](state-model.md)
- [Semantic World](semantic-world.md)
