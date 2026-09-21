---
title: Memory Model
tags: [memory, context, hierarchy, cache, compression]
related: [../operations/knowledge-compression.md, ../operations/semantic-indexing.md, ../core/workflow.md]
glossary: [Memory Hierarchy, Structural Memory, Episodic Memory, Semantic Memory, Working Memory, Global Memory, Domain Memory, Task Memory, Ephemeral Context, Context Assembly]
priority: required
reading_order: 5
---

# Memory Model

Status: **Future design; no production memory hierarchy implementation** as of
2026-07-26.

> **⚠️ Aspirational design document.** The 4-layer hierarchy, context assembly
> algorithm, cache strategy, and memory types below are **not yet implemented**.
> Only the `MemoryStore` trait interface exists (`crates/core/src/memory/mod.rs`:
> `MemoryLayer::{Global, Domain(String), Task, Ephemeral}` with
> `store`/`retrieve`/`contains` and `MemoryError`) — no implementations.
> See [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Design Principle

The number one cause of failure in AI systems is **memory pollution** — models
drowning in irrelevant context or forgetting critical information. koteli solves
this with a strict multi-layer memory hierarchy: prune aggressively, assemble
minimal task snapshots, never dump everything.

## Memory Hierarchy

| # | Layer | Scope | Contents | Storage | Lifetime |
|---|-------|-------|----------|---------|----------|
| 1 | Global Memory | Repository | Coding rules, repo structure, ADR history, config, manifests | Persistent, read-only to all agents | Permanent, manual eviction |
| 2 | Domain Memory | Lead agent | API contracts, schemas, conventions, cross-module relations, domain episodic past | Persistent; read/write by lead, read-only by workers | Session (or manual); LRU with pins; ~10 MB |
| 3 | Task Memory | Worker | Target files, read-only direct dependencies, spec + acceptance criteria, symbols, related tests | In-memory snapshot, exclusive to one worker | Task duration, discarded on complete (~5K tokens) |
| 4 | Ephemeral Context | Current execution | Reasoning chain, instructions, code excerpts (not full files), tool results | LLM context window, single call | Single inference, discarded on response |

## Memory Types by Function

Orthogonal to layers — functional type decides *what* to retrieve, scope
decides *where from*:

| Type | Contents | Source | Storage | Access | TTL |
|------|----------|--------|---------|--------|-----|
| **Structural** | Module graph, symbol table, imports, ownership | tree-sitter AST (deterministic, never AI) | SQLite index, incrementally updated | Random lookup by symbol/path | Persistent; invalidated on file change |
| **Episodic** | Past outcomes, root causes, fix attempts, observations | Event log + reasoning traces | SQLite append-only log, indexed by task kind + scope | Similarity search ("has this failed before?") | Configurable (7–90 d); LRU, critical failures pinned; ~100K entries |
| **Semantic** | Conventions, ADRs, tradeoffs, naming | ADR docs, manual config, human rules | SQLite + versioned markdown ADRs | Compiled into task instructions, never dumped raw | Permanent; human-approved updates only |
| **Working** | Active reasoning, partial results, tool outputs | Current execution | Context window + agent-scoped store | Sequential, within one task | Agent lifetime (~10K tokens); always fresh |

```
Scope (WHERE) →    Global   Domain   Task   Ephemeral
Function (WHAT) ↓
  Structural         ✓        ✓       ✓
  Semantic           ✓        ✓
  Episodic                    ✓       ✓
  Working                                     ✓
```

## Context Assembly

Per task: resolve target files (spec) → resolve dependencies (code graph) →
load global rules + domain conventions → check episodic memory for related
failures → prune below relevance threshold → assemble minimal snapshot →
cache keyed by task kind + scope hash (skip on first assembly, hit on retries
or similar tasks). Assembly budgets: full content for targets, summaries for
dependencies, type signatures for transitive deps only (default 4000 tokens).

## Cache Strategy

Layers: L1 in-memory HashMap (task duration) → L2 SQLite (session, indexed by
task kind + scope hash) → L3 files (persistent structural/semantic). Keys:
task kind + module hash, symbol lookups, dependency subgraphs, assembled
prompt prefixes. Invalidation: event-driven on file change (structural),
TTL-based (episodic), explicit domain flush, global generation counter on
structural changes. Coherence: strong for structural/semantic, best-effort
for episodic, none for working/ephemeral.

## Anti-Patterns

- Give every agent the full repository context
- Keep AI context across unrelated tasks
- Rely on the LLM to "remember" past decisions
- Share mutable memory between agents
- Load files that aren't directly relevant to the task

---

## Related documents

| Document | Relationship |
|----------|-------------|
| [Knowledge Compression](../operations/knowledge-compression.md) | How context is reduced for AI invocation |
| [Semantic Indexing](../operations/semantic-indexing.md) | Source of structural memory (symbols, graphs) |
| [Workflow](../core/workflow.md) | How memory feeds the context assembly step |
| [Glossary](../glossary.md) | Memory-related terminology |
