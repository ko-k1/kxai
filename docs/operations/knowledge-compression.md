---
title: Knowledge Compression
tags: [compression, context, tokens, optimization, pruning]
related: [../agents/memory-model.md, ../operations/semantic-indexing.md, ../core/workflow.md, ../operations/model-router.md, ../architecture/smart-compaction.md]
glossary: [Knowledge Compression, Compression Pipeline, Dependency Pruning, Graph Reduction, Relevance Scoring, Context Assembly, Smart Compaction, Chat Compaction]
priority: recommended
reading_order: 7
---

# Knowledge Compression

Status: **Future — compression-pipeline design; no production implementation** as of 2026-07-26. Current bounded eager context lives in the [worker agent](../agents/worker-agent.md) and [workflow](../core/workflow.md).

## Scope

Deterministic context reduction for task/agent context assembly before an AI
invocation — not the chat `/compact` command. For chat/session compaction
(the wired `/compact` command and planned helpers), see [Smart Compaction
Architecture](../architecture/smart-compaction.md).

## The Problem

Context is the #1 operational cost: every token costs money, and irrelevant
tokens degrade reasoning (needle-in-a-haystack) while adding latency. Dumping
a whole repository (100k+ tokens) into context fails on all three axes. The
system side must deterministically reduce task, memory, and repository
information to the minimal semantic subset first: 100k+ raw tokens in,
2–5k covered-but-clean tokens out.

## Compression Pipeline

```
Scope Determination (dependency pruning) → Graph Reduction →
Semantic Retrieval → Summarization → Relevance Scoring
```

**1. Scope Determination** — from the task spec (target module), dependency
graph (transitive imports), impact analysis (affected symbols), and ownership
boundaries:

```rust
struct Scope { target_files: Vec<PathBuf>,      // this task modifies
               dependency_files: Vec<PathBuf>,  // this task reads
               relevant_symbols: Vec<SymbolId>,
               relevant_traits: Vec<TraitId> }
```

**2. Dependency Pruning** — keep direct dependencies and used public APIs;
prune barely-referenced files, unused code paths, and runtime-only concerns
(e.g. 8 candidate files → 4 loaded).

**3. Graph Reduction** — keep only the task-relevant subgraph (e.g. for an
AuthService change: `auth → db (user queries)`, `auth → models (token)`,
`auth → cache (session)`), not the full `auth → db → models → cache → api → ui → infra` chain.

**4. Summarization** — full content for files the task modifies; dependency
files collapse to module path, exports, relevant signatures, and their own
dependencies.

**5. Relevance Scoring** — every item gets `relevance` 0.0–1.0 plus
`token_cost`; sort descending, drop below threshold, fit the task token
budget (default 4000), and mark over-budget items "available on request".

## Compression Strategies by Context Layer

| Layer | Strategy | Ratio |
|-------|----------|-------|
| Global Rules | Never verbatim; compiled into task-specific instructions | 100:1 |
| Domain Memory | Only relevant conventions extracted | 50:1 |
| Task Memory | Full content for targets; summaries for dependencies | 10:1 |
| Ephemeral | Current reasoning chain only | 1:1 |

The memory layers named above (Domain, Task) are from the memory hierarchy that
[ADR-0010](../adr/0010-semantic-world-direction.md) superseded; the ratios still
describe compression targets for the [Context Compiler](../semantic/context-compiler.md).

## Context Assembly Flow

Task created → scope determined → semantic index consulted → dependency graph
pruned → files loaded (targets full; direct deps full-or-summary; transitive
summary-only; out-of-scope excluded) → global rules compiled to instructions
→ episodic memory checked for similar failures → pieces assembled →
oversize triggers further pruning. This assembles a future execution prompt;
it never rewrites persisted chat history or archives messages. Assembled
contexts cache by task signature (kind + target hash) and invalidate when
relevant files change.

## Anti-Patterns

- Dumping full files when summaries suffice
- Loading transitive dependencies (two hops is rarely needed)
- Including irrelevant global rules
- Ignoring the token budget
- Re-compressing per task (same file + kind = same compression)

## Related documents

- [Memory Model](../agents/memory-model.md)
- [Semantic indexing](../operations/semantic-indexing.md)
- [Workflow](../core/workflow.md)
- [Cost-Aware Model Router](../operations/model-router.md)
- [Chat Compaction Architecture](../architecture/smart-compaction.md)
