---
title: Verification Model
tags: [semantic-world, verification, evidence]
related: [evidence-graph.md, semantic-agent.md, ../core/workflow.md]
priority: recommended
reading_order: 15
---

# Verification Model

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

Verification converts observations and evidence into controlled semantic state transitions.

## Principle

```text
LLM assertion
    ≠
verified world fact
```

## Verification Paths

```text
Claim
 ├─ deterministic check
 ├─ test
 ├─ direct observation
 ├─ independent agent observation
 └─ external evidence
```

## Independent Verification

Multiple agents should not be considered independent merely because they are separate model calls.

Independence should be based on distinct evidence acquisition or validation paths where practical.

## Prover / Falsifier

```text
Prover → construct supporting evidence
Falsifier → search for contradictory evidence
Judge → evaluate evidence against explicit criteria
```

## Result States

```text
VERIFIED
PARTIAL
UNVERIFIED
UNKNOWN
CONFLICT
FAILED
STALE
```

## Summary

Verification is an evidence operation, not an opinion vote.

## What exists today

Deterministic verification of code changes is current: the
[validation pipeline](../core/workflow.md) builds, lints, and tests a
proposal before it can merge, and `koteli_core::verification` derives
`VERIFIED`, `PARTIAL`, `UNVERIFIED`, or `FAILED` for each task from the
checks the runtime recorded ([adaptive orchestration](../core/adaptive-orchestration.md#what-exists-today)).
A high-risk change below `VERIFIED`, or one whose task scores 0.80 or more
([model router](../operations/model-router.md#above-080)), merges only when
a human approves it (the completion gate); the approval is recorded beside the checks and never
raises the state. A model's independent review of a high-risk change is
recorded the same way: it can fail a change only through an `unmet`
criterion that quotes a line of the change, and never raises the state.
There is no prover/falsifier arrangement and no verification state for
claims; `UNKNOWN`, `CONFLICT`, and `STALE` are not derived.

## Related documents

- [Evidence Graph](evidence-graph.md)
- [Semantic Agent](semantic-agent.md)
- [Workflow](../core/workflow.md)
