---
title: Semantic Block
tags: [semantic-world, semantic-block, provenance, lifecycle]
related: [semantic-world.md, entity-model.md, semantic-memory.md, evidence-graph.md]
glossary: [Semantic Block, Unknown]
priority: recommended
reading_order: 3
---

# Semantic Block

Status: **Partial — design, proposed; code blocks of Rust definitions (span, content hash, syntactic provenance) are built ([what exists today](#what-exists-today)); the other block types, relations, and lifecycle are Future** as of 2026-11-26.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

A Semantic Block is the fundamental persistent unit of structured information in `koteli`.

It replaces the assumption that useful knowledge is primarily a raw string or token chunk.

A block preserves content together with meaning, provenance, scope, state, and relationships.

## Conceptual Structure

```rust
struct SemanticBlock {
    id: BlockId,
    kind: BlockKind,
    content: ContentRef,
    source: SourceRef,
    scope: Scope,
    version: Version,
    state: BlockState,
    entity: Option<EntityId>,
    relations: Vec<RelationRef>,
    evidence: Vec<EvidenceId>,
    lifecycle: Lifecycle,
}
```

This is conceptual; exact implementation may evolve.

## Initial Block Types

```text
Requirement
Source
Documentation
Configuration
Observation
Claim
Hypothesis
Evidence
TestResult
Log
Event
Failure
Decision
Snapshot
Artifact
Unknown
```

The set is extensible.

## Content vs Meaning

A block has two distinct concerns:

- Content: the original or normalized material.
- Meaning: what the system currently understands that material to represent.

The meaning may evolve without destroying the original source.

## Provenance

Every block should retain enough provenance to answer:

- where did this come from?
- when was it observed?
- which version produced it?
- which parser/agent/tool produced it?
- what scope did it belong to?
- what evidence supports it?

## Scope

Blocks should be scoped explicitly. Possible scopes include:

```text
Global
Project
Repository
Task
Entity
Agent
Conversation
Ephemeral
```

Scope controls visibility and prevents unrelated interactions from polluting long-lived state.

## Relations

Blocks can reference:

- entities
- other blocks
- tasks
- events
- evidence
- causal parents
- source artifacts

Relations should be typed rather than represented only by prose.

## Lifecycle

```text
CREATED
  ↓
PARSED
  ↓
LINKED
  ↓
VALIDATED
  ↓
ACTIVE
  ↓
STALE
  ↓
SUPERSEDED
  ↓
ARCHIVED
```

Not every block must traverse every state.

## Unknown

An `Unknown` block records the absence of sufficient knowledge explicitly.

Unknowns are actionable information. They can trigger:

- observation
- retrieval
- experimentation
- verification
- hypothesis generation
- strategy change

They should not be silently converted into failure.

## Fragmentation

Raw files, logs, messages, and tool output may be fragmented into blocks.

Fragmentation should preserve:

```text
source → fragment → semantic block
```

so that a semantic claim can be traced back to its original material.

## Integrity Rules

A block should not claim stronger semantic state than its evidence supports.

For example:

```text
Observation ≠ Verified Claim
Hypothesis ≠ Fact
LLM Output ≠ World State
```

## Lifecycle management

### State Meaning

- CREATED: block exists but has not been interpreted.
- PARSED: structure extracted.
- LINKED: entities/relations resolved.
- VALIDATED: integrity/provenance checks passed.
- ACTIVE: usable in current semantic state.
- STALE: source or assumptions no longer match current world.
- SUPERSEDED: replaced by a newer semantic representation.
- ARCHIVED: retained for history but not active retrieval.

### No Destructive Rewrite

Semantic updates should preserve provenance and history.

When meaning changes, prefer a new version or block relation over silently rewriting the old evidence.

### Staleness

A block may become stale because:

- repository state changed
- dependency changed
- world version advanced
- source was superseded
- assumptions became invalid

## Summary

Semantic Blocks are the durable semantic atoms from which the Semantic World is constructed.

Lifecycle management preserves semantic continuity without treating old information as current truth.

## What exists today

Each Rust-definition entity carries one `code` block: its line span and the
content hash of those lines, from the syntactic index, versioned by the world
(I-055 S2, [Semantic World](semantic-world.md#what-exists-today)). No other
block type, relation, or lifecycle state is built.

## Related documents

- [Semantic World](semantic-world.md)
- [Entity Model](entity-model.md)
- [Semantic Memory](semantic-memory.md)
- [Evidence Graph](evidence-graph.md)
