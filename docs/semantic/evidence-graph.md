---
title: Evidence Graph
tags: [semantic-world, evidence, verification, epistemics]
related: [verification-model.md, semantic-block.md, causal-graph.md, ../core/workflow.md]
glossary: [Evidence Graph]
priority: recommended
reading_order: 12
---

# Evidence Graph

Status: **Partial — design, proposed; a persisted evidence store of checks, reviews, and commits linked to entities is built ([what exists today](#what-exists-today), I-055 S3); claims, required evidence, and adversarial verification are Future** as of 2026-11-26.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Evidence Graph represents how claims are supported, challenged, verified, or left unresolved.

## Model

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

## Evidence Types

Evidence may originate from:

- repository content
- tests
- tool output
- runtime state
- logs
- external sources
- independent agent observations
- deterministic validators

## Verification

A claim should not become `VERIFIED` merely because multiple agents repeat it.

Independent verification should acquire or reference evidence.

## Adversarial Verification

A useful verification pattern is:

```text
Prover
  ↓
Claim

Falsifier
  ↓
Counter-evidence search

Deterministic Judge
  ↓
Evidence aggregation
```

The falsifier's role is to seek evidence against a claim, not merely disagree rhetorically.

## Unknown

If required evidence cannot be obtained:

```text
UNKNOWN / UNVERIFIED
```

is preferable to fabricated certainty.

## Summary

The Evidence Graph gives `koteli` a structured epistemic layer for deciding what is known, what is supported, and what remains uncertain.

## What exists today

Two current mechanisms are evidence in this sense without a graph around
them: the [validation pipeline](../core/workflow.md) is a deterministic judge
for code changes (build, lint, tests), and every code-graph edge records how
it was derived (`qualified`, `self method`, `import`, `by name`, `macro`), so an answer
says how far to trust it. Since I-055 S3 each finished task's check outcomes,
review verdicts, and commit are kept as evidence linked to entities
([Semantic World](semantic-world.md#what-exists-today)).

## Related documents

- [Verification Model](verification-model.md)
- [Semantic Block](semantic-block.md)
- [Causal Graph](causal-graph.md)
- [Workflow](../core/workflow.md)
