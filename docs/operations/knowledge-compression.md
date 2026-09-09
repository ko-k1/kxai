---
title: Knowledge Compression
tags: [compression, context, tokens, optimization, pruning]
related: [../agents/memory-model.md, ../operations/semantic-indexing.md, ../core/workflow.md, ../operations/model-router.md, ../architecture/smart-compaction.md]
glossary: [Knowledge Compression, Compression Pipeline, Dependency Pruning, Graph Reduction, Relevance Scoring, Context Assembly, Smart Compaction, Chat Compaction]
priority: recommended
reading_order: 7
---

# Knowledge Compression

Status: **Future compression-pipeline design; no production implementation** as of 2026-07-26. Current bounded eager context lives in the [worker agent](../agents/worker-agent.md) and [workflow](../core/workflow.md).

## Scope

This page describes deterministic context reduction for task and agent context assembly before an AI invocation. It is not the chat `/compact` slash command.

For chat/session compaction behavior, including the currently wired deterministic `/compact` command and the planned smart-compaction helpers, see [Smart Compaction Architecture](../architecture/smart-compaction.md).

## The Problem

The #1 operational cost in AI agent systems is **context**. Every token passed to an LLM costs money, and every irrelevant token degrades response quality.

The naive approach — dump the entire repository into the AI's context — fails for three reasons:
1. **Token cost** — A medium-sized repo can be 100k+ tokens. That's $1-5 per invocation.
2. **Reasoning quality** — LLMs perform worse with noisy context (the "needle in a haystack" problem).
3. **Latency** — More tokens = slower response, regardless of relevance.

The solution is **knowledge compression**: the system side (deterministic) reduces task, memory, and repository information to the minimal semantic subset before invoking AI.

```
Raw Repository (100k+ tokens)
    │
    ▼
┌─────────────────────────────────────┐
│        Knowledge Compression        │
│                                     │
│  1. Scope Determination             │
│     └── Dependency Pruning          │
│  2. Graph Reduction                 │
│  3. Semantic Retrieval              │
│  4. Summarization                   │
│  5. Relevance Scoring               │
└─────────────────────────────────────┘
    │
    ▼
Compressed Context (2-5k tokens)
Full coverage of relevant information
Minimal noise from unrelated code
```

## Compression Pipeline

### 1. Scope Determination

Based on the task, determine what is **in scope** and what is **out of scope**:

```rust
struct Scope {
    target_files: Vec<PathBuf>,      // Files this task modifies
    dependency_files: Vec<PathBuf>,  // Files this task reads
    relevant_symbols: Vec<SymbolId>, // Symbols this task touches
    relevant_traits: Vec<TraitId>,   // Traits this task implements
}
```

Derived from:
- Task specification (target module)
- Dependency graph (transitive imports)
- Impact analysis (affected symbols)
- Ownership boundaries

### 2. Dependency Pruning

Not all dependencies are equal. Prune aggressively:

```
Full dependency chain:
  auth/service.rs
    ├── db/user.rs          (KEEP: direct dependency)
    ├── cache/session.rs    (KEEP: direct dependency)
    ├── models/token.rs     (KEEP: direct dependency)
    ├── config/mod.rs       (PRUNE: only 2 lines referenced)
    ├── utils/validators.rs (PRUNE: not used in this code path)
    ├── middleware/logging  (SKIP: runtime concern, no code dependency)
    └── external/jwt        (KEEP: public API used)

→ Compressed: 4 files instead of 8
```

### 3. Graph Reduction

Instead of showing the full code graph, reduce to the subgraph relevant to the task:

```
Full graph:
  auth → db → models → cache → api → ui → infra
                    ↓
Reduced graph (task: modify AuthService):
  auth → db (user queries)
  auth → models (token model)
  auth → cache (session)
```

### 4. Summarization

For files that are relevant but not directly modified, provide summaries instead of full content:

```
Full file (src/db/user.rs, 240 lines):
  ── Complete source ──

Summarized file:
  ┌─────────────────────────────────────┐
  │ File: src/db/user.rs                │
  │ Module: db::user                    │
  │ Exports: User, UserRepo, find_by_id │
  │ Relevant functions:                 │
  │   fn find_by_id(id) -> Result<User> │
  │   fn find_by_email(e) -> Result<User>│
  │ Dependencies: models::User, sqlx    │
  └─────────────────────────────────────┘
```

### 5. Relevance Scoring

Every piece of context gets a relevance score:

```rust
struct ContextItem {
    content: String,
    relevance: f64,       // 0.0 (irrelevant) to 1.0 (critical)
    token_cost: u64,
    source: ContextSource,
}

// Budget: max 4000 tokens for this task
// Items sorted by relevance descending
// Items below relevance threshold are dropped
// Items that exceed budget are wrapped as "available on request"
```

## Compression Strategies by Context Layer

| Layer | Strategy | Compression Ratio |
|-------|----------|-------------------|
| Global Rules | Never passed verbatim; compiled into task-specific instructions | 100:1 |
| Domain Memory | Only relevant conventions extracted; full docs pruned | 50:1 |
| Task Memory | Full content for target files; summaries for dependencies | 10:1 |
| Ephemeral | Only current reasoning chain | 1:1 |

## Context Assembly Flow

```
1. Task created → scope determined
2. Semantic index consulted for affected files/symbols
3. Dependency graph pruned to minimal subgraph
4. Relevant files loaded:
   a. Target files → full content
   b. Direct dependencies → full content or summary
   c. Transitive dependencies → summary only
   d. Out of scope → excluded entirely
5. Global rules compiled into task-specific instructions
6. Episodic memory checked for similar past failures
7. All pieces assembled into Context struct
8. Token budget tracked; oversize triggers further pruning
```

This flow is about assembling a future LLM prompt for task execution. It does not rewrite persisted chat history and does not archive chat messages.

## Cache

Assembled contexts are cached by task signature (task kind + target hash):

```rust
// Cache hit: skip compression, use cached context
// Cache miss: run full pipeline
// Invalidation: relevant files changed since cache timestamp
```

## Anti-Patterns

- **Dumping full files when summaries suffice** — Dependency files rarely need full content
- **Loading transitive dependencies** — Two hops of dependency is rarely needed
- **Including irrelevant global rules** — Not all rules apply to all tasks
- **Ignoring token budget** — Without budget enforcement, context grows unbounded
- **Re-compressing for every task** — Same file + same task kind = same compression
