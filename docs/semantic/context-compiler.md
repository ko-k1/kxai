---
title: Context Compiler
tags: [semantic-world, context, compilation, projection, llm]
related: [semantic-world.md, semantic-block.md, cognitive-state.md, semantic-memory.md, ../adr/0008-graph-projected-worker-context.md, ../architecture/smart-compaction.md]
glossary: [Context Compiler]
priority: recommended
reading_order: 7
---

# Context Compiler

Status: **Partial — the worker code map is the first compiled projection; the general Context Compiler is Future** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Context Compiler transforms persistent structured state into the bounded context presented to an LLM.

It prevents the model context from becoming the system's source of truth.

> Context is a projection, not storage.

## Inputs

```text
World State
Agent State
Task State
Semantic Memory
Entities
Evidence Graph
Causal Graph
Relevant Blocks
Identity / Capabilities
Unknowns
```

## Output

```text
LLM Context
```

The output should contain only the information relevant to the current cognitive step.

## Projection

```text
Semantic World
      │
      ▼
Relevance / Scope
      │
      ▼
Evidence / Dependency Filtering
      │
      ▼
Conflict / Staleness Detection
      │
      ▼
Context Compilation
      │
      ▼
LLM
```

## Context Selection

Selection should consider:

- task scope
- current entity
- dependency graph
- causal ancestry
- evidence requirements
- unresolved unknowns
- agent capability
- permissions
- current world version
- recent observations
- relevant memory

## Conversation

Conversation history is not automatically equivalent to task context.

An ephemeral conversational question can receive a small context projection without injecting the entire active orchestration state.

## Compaction

Compaction should preserve semantic structure rather than merely deleting tokens.

Important information should remain represented as:

```text
Entity
State
Evidence
Decision
Dependency
Unknown
Causal relation
Snapshot
```

## Failure Handling

The compiler should make missing information explicit:

```text
UNKNOWN: evidence for X is unavailable
STALE: source was generated against World v40
CONFLICT: sources disagree
```

It should not silently fill gaps with model-generated facts.

## Summary

The Context Compiler is the boundary between persistent cognition infrastructure and transient model context.

## What exists today

- The [worker code map](../adr/0008-graph-projected-worker-context.md)
  compiles a bounded projection of the code around a task's files from the
  code graph: callers and callees within a fixed distance, each relation
  tagged with how it was derived, capped in size, and ending with what it
  could not cover (files outside the index, a still-refreshing index, cut
  entries) — an explicit form of the `UNKNOWN` and `STALE` notes above.
- [Conversation compaction](../architecture/smart-compaction.md) shrinks chat
  history by summary. It is token compaction, not the semantic compaction
  this page describes.

## Related documents

- [Semantic World](semantic-world.md)
- [Semantic Memory](semantic-memory.md)
- [Cognitive State](cognitive-state.md)
- [ADR-0008: Graph-projected worker context](../adr/0008-graph-projected-worker-context.md)
- [Smart compaction](../architecture/smart-compaction.md)
