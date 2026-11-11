---
title: Semantic Memory
tags: [semantic-world, memory, retrieval, provenance]
related: [semantic-block.md, context-compiler.md, ../agents/memory-model.md, ../adr/0010-semantic-world-direction.md]
glossary: [Semantic Memory]
priority: recommended
reading_order: 16
---

# Semantic Memory

Status: **Future — design, proposed; supersedes the earlier memory hierarchy design; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

Semantic Memory stores durable structured knowledge derived from Semantic Blocks, entities, evidence, decisions, and history.

## Memory Is Not Context

```text
Semantic Memory
      ↓
Context Compiler
      ↓
Temporary LLM Context
```

The prompt is a projection of memory, not the memory itself.

## Stored Objects

Memory may retain:

```text
Entities
Semantic Blocks
Evidence
Decisions
Snapshots
Failures
Unknowns
Relationships
Causal References
```

## Retrieval

Retrieval should be driven by semantic relevance and task dependencies, not only lexical similarity.

## Consolidation

Successful and verified information may be promoted into durable semantic state.

Unverified or stale information should retain its status rather than being silently consolidated as fact.

## Memory architecture

### Architectural Extension

The memory system remains a persistence and retrieval layer, but semantic memory becomes a first-class representation above raw storage.

```text
Raw Storage
    ↓
Semantic Blocks
    ↓
Entities / Relations
    ↓
Semantic Memory
    ↓
Context Compiler
```

### Memory Classes

Useful distinctions include:

```text
Source Memory
Semantic Memory
Episodic / Event Memory
Decision Memory
Failure Memory
Unknown Memory
```

The exact storage backend may vary.

### Provenance

Memory entries retain source, version, scope, and semantic state.

### Retrieval

Retrieval should respect task scope and dependency relevance.

### Staleness

Memory is not automatically current truth. Entries can become stale or superseded as World State changes.

## Summary

Semantic Memory provides durable continuity while Context Compiler controls what an agent sees at each cognitive step.

Memory provides durable semantic continuity; the current world and verification state determine whether remembered information remains applicable.

## What exists today

No memory layer is built. The only code is an unimplemented
`MemoryStore` trait, described with the superseded hierarchy in the
[memory model](../agents/memory-model.md).

## Related documents

- [Semantic Block](semantic-block.md)
- [Context Compiler](context-compiler.md)
- [Memory model (superseded design)](../agents/memory-model.md)
- [ADR-0010: Semantic World as the architectural direction](../adr/0010-semantic-world-direction.md)
