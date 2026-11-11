---
title: "ADR-0010: Semantic World as the Architectural Direction"
tags: [adr, decision, semantic-world, context, memory, architecture]
related: [../semantic/overview.md, ../architecture/architecture.md, ../agents/memory-model.md, ../vision/roadmap.md, 0007-syntactic-code-graph.md, 0008-graph-projected-worker-context.md]
glossary: [Semantic World, Context Compiler]
priority: required
reading_order: 10
---

# ADR-0010: Semantic World as the Architectural Direction

Status: **Partial — accepted decision; most of the architecture it chooses is
not built** as of 2026-11-11. The [overview](../semantic/overview.md) says
what is built.

**Date:** 2026-09-24

## Context

Model context is assembled from conversation history, files, and tool
output, and the transcript is, in effect, the only record of what an agent
understood. That makes context grow without structure, lets model assertions
pass for facts, and loses reasoning when the world changes underneath a task.

Two design sources propose a different shape:

- A set of design notes on context retrieval and routing. Their decisions:
  retrieve context by graph distance from an entry point rather than by
  string or embedding similarity; map an issue to graph nodes through an
  explicit, explainable reasoning step, because an embedding score cannot
  justify a choice after the fact; keep domain logic (graph construction,
  traversal, reasoning scaffolding) in the harness so models stay
  replaceable; and decide a request's needs while it runs, accumulating them,
  rather than classifying the whole request up front.

  The notes give security investigation as the motivating case: finding a
  vulnerability is call-graph and data-flow tracing — who calls this, how far
  an input travels — and with those relations held as a graph, taint-style
  questions become graph queries instead of relations the model re-infers
  every time.
- A 17-document proposal for a **Semantic World**: structured, versioned,
  evidence-aware state from which a **Context Compiler** projects each model
  call's context, with cognitive transactions, evidence and causal graphs,
  and semantic memory.

The first slices already exist: the syntactic code graph
([ADR-0007](0007-syntactic-code-graph.md)) and the worker code map
([ADR-0008](0008-graph-projected-worker-context.md)), a bounded, provenance-
tagged projection that states what it could not cover.

## Decision

1. **The Semantic World is koteli's architectural direction.** Context
   becomes a projection of structured world state, not the store of record.
   The runtime stays the only authority over state; models propose, observe,
   and reason. The design lives in [`docs/semantic/`](../semantic/overview.md),
   every page labelled Future or Partial.
2. **The existing architecture is its substrate, not something it replaces.**
   The daemon, runtime, scheduler, event journal, repository, validation, and
   capability layers stay as they are; [Architecture](../architecture/architecture.md)
   maps each proposed layer onto them. Where the proposal improves an earlier
   Future design, the old page absorbs the improvement: consistency (versioned
   world, explicit conflict), agents (execution and cognitive state as
   separate axes; no authority from generated text), and the roadmap.
3. **Semantic memory supersedes the memory hierarchy design.** The earlier
   Global/Domain/Task/Ephemeral hierarchy, its L1–L3 cache, and its context
   assembly algorithm in the [memory model](../agents/memory-model.md) are
   withdrawn in favour of [semantic memory](../semantic/semantic-memory.md).
   Carried over: its anti-patterns, and structural memory from deterministic
   parsing, which now exists as the code graph.
4. **Execution state and semantic state stay separate axes.** `TaskState` is
   unchanged; semantic, cognitive, and interaction state are added beside it,
   never folded into one enum.
5. **Each piece lands through its own decision.** This ADR adopts a
   direction; every component that gets built is recorded by its own ADR, as
   ADR-0007 and ADR-0008 were.

## Scope

- **Beyond code.** Requests about binary files, file-structure operations
  (move, delete, permission changes), or general questions do not fit the
  code-symbol graph. Forcing them through it costs latency or produces
  graph-style justification where none applies, so they take a lighter path.
  That path is not unchecked: placing binaries or changing permissions can be
  security-relevant, so it still needs lightweight rule-based checks.
- **The Git service is out of scope.** The notes describe a separate
  Git/VCS service (Lore) that makes the opposite trade: a small
  embedding-based model for frequent, latency-critical triggers such as push
  hooks, with no reasoning step. koteli is the infrequent, latency-tolerant,
  deep-investigation side. Lore's open question — train an embedding model
  from scratch or fine-tune an existing code-embedding model — belongs to
  that service.

## Open questions

Carried from the design notes, undecided:

- How finely a task's accumulated semantic state is written: after every
  tool call, or at milestones such as a completed read or search.
- Whether a request's first judgment is final or a provisional entry that
  later steps can revise, and how the first tool call is chosen before any
  state exists.
- Which lightweight rules check the non-graph path (binary placement,
  permission changes).

## Rationale

- **Deterministic state belongs to the system.** It is the founding
  principle, extended from scheduling and files to what agents know.
- **Explainable retrieval.** Graph edges and evidence say why something is in
  context; the code map already works this way.
- **Model independence.** Structure held outside the model survives a change
  of model.
- **Routing is a user-facing cost.** Response quality and speed are both
  first-order: sending a simple request down the heavy graph-reasoning path
  costs latency, and sending a code-understanding request down the light path
  costs accuracy. Routing accuracy is therefore a UX concern, which is why
  requirements accumulate during a task instead of being fixed up front.

## Consequences

- The documentation now describes a large unbuilt design; every such page is
  labelled, and [dev/gaps.md](../../dev/gaps.md) tracks it.
- Future work is judged against this direction: new context sources should be
  projections with provenance, not transcript growth.
- Nothing about current behaviour changes.

## Alternatives considered

### 1. Keep the transcript as the source of truth

The status quo. Simple, but context grows without bound or structure, and a
model's claim cannot be told from a verified fact.

### 2. Embedding similarity for retrieval

Cheap and general, but unexplainable: nothing records why a chunk was chosen,
which matters most for security investigation.

### 3. An up-front request classifier

Routes each request once, but real requests are composite ("list the files,
then study one"); a single early decision serves them badly.

### 4. Keep the memory hierarchy beside semantic memory

Two overlapping Future designs for one concern; readers could not tell which
to build.

## Related documents

- [Semantic architecture overview](../semantic/overview.md)
- [Architecture](../architecture/architecture.md)
- [Memory model](../agents/memory-model.md)
- [Roadmap](../vision/roadmap.md)
- [ADR-0007: A Syntactic Code Graph for Chat Turns](0007-syntactic-code-graph.md)
- [ADR-0008: Graph-Projected Context for Task Workers](0008-graph-projected-worker-context.md)
