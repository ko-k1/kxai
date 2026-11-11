---
title: "ADR-0008: Graph-Projected Context for Task Workers"
tags: [adr, decision, code-graph, worker, context, semantic]
related: [0007-syntactic-code-graph.md, ../agents/worker-agent.md, ../operations/semantic-indexing.md, ../agents/memory-model.md]
glossary: [Code Graph, Code Map, Edge Provenance]
priority: required
reading_order: 8
---

# ADR-0008: Graph-Projected Context for Task Workers

Status: **Current — accepted decision** as of 2026-09-23.

**Date:** 2026-09-23

## Context

A task worker's context is its target files and the root `Cargo.toml`. What
calls the code it edits, and what that code calls in other files, it must find
with `grep_code` and `read_file`, one tool round and one whole file at a time.

[ADR-0007](0007-syntactic-code-graph.md) built a syntactic code graph that
answers those questions deterministically, but only chat turns can query it.
Retrieval scoped by symbolic distance, rather than by text search, is the
direction the context design notes set; a projection of structured state into
the model's context is the first step toward a context compiler.

## Decision

1. **The system compiles a code map into the worker's context.** When a
   worker is built, `ApplicationBehaviorFactory` asks the daemon's
   `CodeGraphService` for a code map of the task's Rust targets and hands it
   to `CodeWorkerInput::with_code_map` as plain text. The worker places it
   after the files as untrusted repository content. `koteli-agents` sees text
   only and stays free of `koteli-semantic`.
2. **What the map holds.** For each callable, non-test definition in a target
   file that has any edge: its callers one level up and its callees two levels
   down, each with its path, line, and how the call was matched (ADR-0007's
   provenance and candidate count). A definition in another file is quoted by
   its header, the source up to its body. Test callers are counted, not
   listed. Name-only method calls are summed up in one line, as in the chat
   tools.
3. **What the map cannot say, it says.** A target missing from the index is
   named as such. Files the index skipped, the index's file cap, entries cut by
   the size limit, a refresh still running, and an index that could not be
   built are each stated. A
   preamble tells the model that unresolved macros, trait dispatch, and
   imports mean an unlisted caller is not proof of none.
4. **Bounded, and never in the runtime's way.** The runtime builds a behavior
   inline in its dispatch loop, so a slow build holds up every task, cancel,
   and command. The index refresh therefore runs as its own task, and worker
   creation waits at most 1 s for it. A refresh cut off by that wait keeps
   running: the map is drawn from the index as it stood, with a note that it
   may be out of date, or, before the first index exists, is one line saying
   the index is still being built. The next task gets the finished index. An
   index error likewise yields a one-line map. A map is at most 16 KiB and
   keeps whole entries; it counts toward the worker's 4 MiB context limit and
   is replaced by a note, never a failure, when the files already fill it.
5. **Only where the graph sees the worker's files.** The daemon keeps one
   graph per directory: chat turns and workers share it when tasks commit to
   the project, a task repository elsewhere gets its own, and in-memory mode
   gets none. A worker without read permission, a coordinator, and a task
   without Rust targets get no map.

## Rationale

- **Deterministic retrieval belongs to the system.** The graph is computed
  once per refresh; the model spends its tokens on the change, not on
  rediscovering call sites.
- **Provenance travels with every edge**, so the model knows which
  relationships syntax vouches for.
- **Plain text keeps the boundary.** Agents consume a string, so the graph's
  types and its dependency stay in `koteli-application`.

## Consequences

- Worker creation waits at most 1 s for an index refresh. The first index
  after a daemon start usually takes longer, so the first task often runs
  without a map, while the index it started finishes for the next one.
  Amended 2026-09-23: the daemon now builds every graph in the background once
  it has started (`CodeGraphService::warm`), and closes them at shutdown so a
  running build stops between files and writes nothing. Only a task that
  arrives before that build finishes runs without a map.
- The map reflects the files on disk when the worker is built. It does not
  follow the worker's own edits, so workers still do not get the chat tools,
  whose answers would be stale against the worker's private overlay.
  Amended 2026-09-24: workers granted `read` now get `find_symbol`,
  `find_references`, and `call_graph`, answered over the worker's private
  overlay, so a query sees what the worker has written but not yet merged
  (alternative 1 below). The code map itself still reflects the files on
  disk when the worker is built.
- Rust only, with ADR-0007's resolution limits.

## Alternatives considered

### 1. Give workers the chat tools

Lets the model ask exactly what it needs, but costs a tool round per question,
and the index reads the disk while the worker's edits live in its overlay, so
answers about its own changes would be wrong. Future, with an overlay-aware
view. Adopted 2026-09-24 alongside the code map: the tools read through the
worker's overlay (see Consequences).

### 2. Include whole neighbor files

Complete, but a caller's file can be 1 MiB; the header is what an edit must
stay compatible with.

### 3. Rank neighbors by embedding similarity

Rejected: similarity cannot justify why a node was chosen, and call edges can.

## Verification

- `crates/application/src/code_graph/projection/tests.rs` — callers and
  callees with provenance and quoted headers; test callers counted; targets
  outside the index and non-Rust targets; an unavailable index; a change on
  disk picked up by the same service; the size limit keeping whole entries; a
  refresh that outlasts the wait finishing in the background, with the
  still-building and possibly-stale notes.
- `crates/agents/src/worker/tests.rs` — the map follows the files in the
  worker's first request, and is replaced by a note when the context limit is
  reached.
- `crates/application/src/agent/factory.rs` — a map only with a configured
  graph and read permission; Windows-separated targets.
- `crates/semantic/src/index/tests.rs` — `definitions_in`.

## Related documents

- [ADR-0007: A Syntactic Code Graph for Chat Turns](0007-syntactic-code-graph.md)
- [Worker agent](../agents/worker-agent.md)
- [Semantic indexing](../operations/semantic-indexing.md)
