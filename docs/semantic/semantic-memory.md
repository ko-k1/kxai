---
title: Semantic Memory
tags: [semantic-world, memory, retrieval, provenance]
related: [semantic-block.md, context-compiler.md, ../agents/memory-model.md, ../adr/0010-semantic-world-direction.md]
glossary: [Semantic Memory]
priority: recommended
reading_order: 16
---

# Semantic Memory

Status: **Partial — the project memory's store, recording, listing, retrieval into workers, supersession, trimming, and links to the definitions items are about are built (I-054, I-055 S5); kept only with `[subagents] run_coding_task = true` (I-098 S5); the rest of Semantic Memory is Future** as of 2026-12-14.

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

## Project memory (design)

**Accepted by the user 2026-11-26 (I-054 S1), with the three decisions below (workers only); items, writers, storage, supersession, and listing built (S2), retrieval and context built (S3), supersession by covering decisions and stale-first trimming built (S4).** The
first built part of Semantic Memory: what the system itself learned about a
project, kept across tasks, found by what a new task touches, and given to
its worker as data. It replaces the unimplemented `MemoryStore` trait and its
superseded layers (Global, Domain, Task, Ephemeral).

### Evidence

- **Task outcomes are recorded, then forgotten.** Each task's record keeps
  its checks, timing, plan, and committed files with their hashes
  (`TaskRecord`, newest 200 finished kept), but no later task reads them; a
  second task on a file repeats the first one's failure.
- **Some of it is the system's, some is a model's.** Failed checks, the
  verification state, committed hashes, and unresolved coupling are the
  system's facts. A review finding's reason and a worker's report are model
  output, already labelled so in reports.
- **Workers already take a bounded, provenance-tagged projection.** The code
  map (`code_graph/projection.rs`) is the Context Compiler's first output:
  bounded, tagged by source, explicit about what it could not cover.
- **Relevance has a deterministic basis.** The code graph answers which files
  depend on a target (two hops, `file_dependents`), and committed hashes
  answer whether a file moved on since.

### Recommended shape

1. **Items.** A memory item is one of:
   - `failure`: an attempt's change failed a check (name, the system's
     message), or a grounded review finding (criterion, quoted line), with
     the files it concerns;
   - `decision`: a merged task's change (its description, the files it
     committed with their hashes, its verification state);
   - `unknown`: what a task could not settle (unresolved coupling, a criterion
     the reviewer left unclear, a dispute left to a human).
   Each keeps its source task, time, files with content hashes, and its
   provenance per field (`system`, or `model:<role>` for a quoted model
   sentence, which stays data).
2. **Status.** `verified` (a decision merged `VERIFIED`), `unverified` (any
   other decision, every failure and unknown), `stale` (a file it rests on
   no longer has the recorded hash), `superseded` (a later merged decision on
   the same files replaced a failure or decision). Nothing becomes
   `verified` from a model's words.
3. **Writers.** The daemon records items when a task ends, from its record
   (checks, verification, committed files, plan) and the review's grounded
   findings; nothing else writes them.
4. **Storage.** One JSON Lines file per project,
   `~/.koteli/runtime/<project-hash>/memory.jsonl`, each line a versioned item
   (`memory_version: 1`), appended by the daemon's one writer and rewritten
   (temp file, sync, rename) when it compacts: the newest 500 items kept,
   superseded ones dropped first.
5. **Retrieval.** For a task: items whose files meet its targets, their
   dependents and dependencies (the code graph's two hops), skipping
   `stale` and `superseded`; ordered failures before unknowns before
   decisions, newest first; at most 8 items and 2 KB.
6. **Context.** A `Project memory` message after the code map, as untrusted
   data, one line per item: `[failure · unverified · 2026-11-25 · task-1a2b]
   TypeCheck failed on src/auth.rs: expected bool, found Option<bool>`, with
   model sentences marked as such. A worker with nothing relevant gets none.
7. **Staleness and consolidation.** At retrieval and in listings, an item
   whose file hashes moved on reads `stale`; when a task merges, earlier
   failures and decisions on exactly its files become `superseded`.
8. **Surface.** `koteli-cli memory list [--file <path>] [--output json]`
   over a new `memory.list` RPC, so the user sees what workers will be told.

### Changes for the user to decide

- Persisted: the new `memory.jsonl` and its item format (version 1).
- Wire: the `memory.list` RPC and `koteli-cli memory list` (additive).
- Whether chat turns read memory too (recommended: workers only first).

### Unknowns

- Whether remembered failures change real models' second attempts (the
  live check uses a stub; a Kilo run can try it).
- How large a memory grows on a busy project before 500 items is too few.

### Decisions (accepted 2026-11-26)

1. Items, statuses, writers, and retrieval as above; workers only.
2. The `memory.jsonl` store, version 1, newest 500 kept.
3. `memory.list` and `koteli-cli memory list`.

## Taught memory (design, ADR-0019)

What the user teaches, as opposed to what tasks taught: preferences,
corrections, and decisions the user states, kept in two Markdown files the
user can edit (theirs, for every project, and the project's), written by
the root's `remember` tool, and given to every turn and worker after
`AGENTS.md`. Designed and accepted in
[ADR-0019](../adr/0019-taught-memory.md); the files, `remember`, and the
memory in every turn and worker (I-093 S2), and `/memory` with its
removal (S3) are built
([conversational agent](../agents/conversational-agent.md#taught-memory)).

## What exists today

Only a daemon with `[subagents] run_coding_task = true`, whose tasks it is
recorded from, keeps the project memory (I-098 S5): a default daemon reads
and writes no `memory.jsonl`, and `memory list` shows only what the user
taught ([taught memory](../adr/0019-taught-memory.md)).

An item about a definition reaches a task on the definition it was renamed
or moved to (I-080 S3, [renamed definitions](semantic-world.md#built-so-far-i-080)).

The project memory records and lists (I-054 S2, 2026-11-26):

- **Items** (`koteli-core::memory`): `items_from` derives a `failure` per
  distinct failed check across a finished task's attempts (`model:reviewer`
  provenance for `Review`), a `decision` for a merged task (`verified` only
  when its checks assess `VERIFIED`, files from its commit; a sub-task records
  none, its change landing in its parent's commit), and an `unknown` per
  unresolved plan item; `supersede` marks `superseded` every earlier item of
  another task whose files a new decision all covers. Running tasks teach
  nothing.
- **Recording**: `MemoryKeepingStore` wraps the daemon's task record store;
  once a terminal record is saved, its items are recorded with each target's
  hash now. A failed memory write is logged and never fails the task.
- **Storage**: `~/.koteli/runtime/<project-hash>/memory.jsonl`, one
  `memory_version: 1` item per line, rewritten through temp file, sync,
  rename; an item id is recorded once; past 500 items, superseded ones go
  first, then stale ones (every remembered file is hashed only when a
  record would pass the limit), then the oldest. A line of another version or unreadable is skipped and
  logged, and kept in the file until the next rewrite.
- **Listing**: `memory.list` (`file?`) and `koteli-cli memory list [--file
  <path>]` (`--output json`: one item per line), newest first, each item
  marked `stale` when a file it rests on no longer has the recorded hash.
- **Statements**: a check's message on one line (` | ` between its lines,
  at most 400 characters, test harness thread ids removed), so attempts
  that failed alike are one item; a failed `cargo test` names its test and
  assertion.
- **Retrieval** (S3): each fresh worker attempt that may read gets, after the
  code map, the items resting on its targets or on their code-graph
  dependents (two hops), leaving out superseded and stale ones, failures then
  unknowns then decisions, newest first, at most 8 items and 2 KiB, as
  untrusted data (`worker_project_memory`); nothing relevant, no block. The
  graph gives no dependencies (files the targets use), so those are not
  searched. Chat turns do not read it.
- **Definitions** (I-055 S5): an item may name the definitions it is about
  (`entities`, optional in version 1): a decision, those its commit changed
  (its commit evidence); a failure, the definition around each
  `path.rs:<line>` its message names, in the file as it is when the task ends
  (the attempt's own lines can be a few off; a line in test code names none).
  A worker also gets the items about definitions in files its targets depend
  on (one hop) whose names a target's text holds. `memory list` prints them
  (`· about add`). Statements drop a compiler's gutter lines.
- **Not yet**: whether a real model avoids a remembered failure is
  unobserved (the live checks used the scripted stub).

## Related documents

- [Semantic Block](semantic-block.md)
- [Context Compiler](context-compiler.md)
- [Memory model (superseded design)](../agents/memory-model.md)
- [ADR-0010: Semantic World as the architectural direction](../adr/0010-semantic-world-direction.md)
