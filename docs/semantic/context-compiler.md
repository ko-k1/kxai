---
title: Context Compiler
tags: [semantic-world, context, compilation, projection, llm]
related: [semantic-world.md, semantic-block.md, cognitive-state.md, semantic-memory.md, ../adr/0008-graph-projected-worker-context.md, ../architecture/smart-compaction.md]
glossary: [Context Compiler]
priority: recommended
reading_order: 7
---

# Context Compiler

Status: **Partial — the worker code map is the first compiled projection; a first general compiler compiles each worker's hints under one budget with a header ([I-060](#the-first-compiled-projection-design-i-060) S2); the Semantic World facts and the reviewer are not built yet** as of 2026-11-27.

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

## The first compiled projection (design, I-060)

**Accepted by the user 2026-11-27 (I-060 S1), with every recommendation below (the budget from the window, the order, the header and markers, the reviewer as the second consumer). Built for workers (S2, [what exists today](#what-exists-today)); the Semantic World section (S3) and the reviewer (S4) not yet.**

### Evidence

A worker's first request today is assembled by `assemble_context`
(`crates/agents/src/worker/context.rs`) from blocks each capped on its own:

| Block | Source | Own cap | When it does not fit |
|---|---|---|---|
| Task instruction, retry feedback | the task | none | always sent |
| Target files | the overlay | whole up to 32 KiB, else an outline up to 16 KiB | the task fails past 4 MiB in total |
| `Cargo.toml` (code targets) | the overlay | counted in the 4 MiB | the task fails |
| Project instructions | `AGENTS.md` and the like | its loader's | replaced by an "omitted" line |
| Code map | the code graph ([ADR-0008](../adr/0008-graph-projected-worker-context.md)) | 16 KiB | replaced by an "omitted" line |
| Project memory | `memory.jsonl` (I-054, entity-matched since I-055 S5) | 2 KiB | replaced by an "omitted" line |
| Recent events | the journal (I-059 S3) | 10 lines, 1.5 KiB | replaced by an "omitted" line |

So the only shared bound is 4 MiB, far above any model's window; memory and
recent events are not even added to the running total; a block the worker
never sees leaves no trace beyond a one-line note; nothing says which world
version the context describes; and an unreadable source (a memory store
that fails to load, a code graph still building) is logged, not told to the
worker. A profile may declare `context_window` (tokens); most do not.

### Decisions

1. **Where.** A pure `koteli_core::context` compiler: it takes sections
   (name, priority, required or optional, items, own cap) and a budget, and
   returns the messages and a ledger (what each section used, what was
   omitted and why). No I/O: the application gathers the sources as it does
   now, and the worker's `assemble_context` hands them to the compiler.
   *Alternative*: compile in the application and pass finished messages;
   rejected because the worker owns the file reads the budget depends on.
2. **Budget.** One byte budget for the optional sections, after the
   required ones: 25 % of the profile's `context_window` at 4 bytes a token
   when it is declared, else 64 KiB; never below 16 KiB. The required
   sections (task, retry feedback, target files, `Cargo.toml`) are always
   sent and keep today's 4 MiB failure; they are not counted against the
   optional budget. *Alternatives*: a config key `[context] budget_bytes`
   (a new key, ask first; not needed for a first slice), or a share of the
   whole window including files (it would starve hints for a large file).
3. **Priority.** Optional sections are filled in this order, each still
   within its own cap: project instructions, code map, project memory,
   Semantic World facts (S3), recent events. List sections (memory items,
   world facts, event lines) keep the whole items that fit, most relevant
   first; the instructions and the code map are kept whole or omitted.
4. **Header.** The compiled context begins with one message (untrusted
   data, source `worker_context_header`): the world version it was compiled
   at, the budget and what was used, and one line per section that was cut
   or left out: `Omitted: recent events (3 of 8 lines; budget)`,
   `UNKNOWN: project memory (the store could not be read)`,
   `STALE: code map (built at world v10; now v12)`. A section with nothing
   to say (no memory about these files) is neither shown nor listed.
   `STALE` applies only to a source that records the world version it was
   built at (the Semantic World facts in S3; the code map only if its graph
   records one).
5. **Messages.** Each section stays its own untrusted message with today's
   source tag, so prompts, tests, and recorded conversations keep their
   shape; the header is added before them.
6. **Consumers.** Workers first (S2), then the reviewer's request (S4: it
   gets the project memory and the target definitions' evidence under the
   same compiler); the chat agent's delegation later. A resumed attempt
   keeps its restored conversation and is not compiled again.
7. **Configuration and persistence.** None: no config key, no persisted or
   wire change.

### Decided

Decisions 2 (the budget rule), 3 (the order), 4 (the header and markers),
and 6 (the reviewer as the second consumer), accepted 2026-11-27.

## What exists today

- Compiled worker hints (I-060 S2): `koteli_core::context::compile` fills
  a fresh worker attempt's optional sections, in order project
  instructions, code map, project memory, recent events, under one budget
  (25 % of the profile's `context_window` at 4 bytes a token, else 64 KiB,
  at least 16 KiB): a whole section or, for memory and recent events, the
  whole lines that fit. A header message (untrusted data, source
  `worker_context_header`) comes before them: `Compiled context at world
  v<N>: <used> of <budget> bytes for hints …` (`world unknown` without a
  world), then `Omitted: <section> (budget)` or `(<k> of <n> lines;
  budget)`, and `UNKNOWN: project memory (the store could not be read)` or
  `UNKNOWN: recent events (the journal could not be read)`. The task, retry
  feedback, target files, and `Cargo.toml` are sent as before and keep the
  4 MiB failure; a resumed attempt keeps its restored conversation. `STALE`
  waits for a source that records its world version (S3).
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
