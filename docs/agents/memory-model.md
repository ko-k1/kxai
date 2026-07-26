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

> **⚠️ Aspirational design document.** The 4-layer memory hierarchy, context assembly
> algorithm, cache strategy, and all memory types (Structural, Episodic, Semantic, Working)
> described here are **not yet implemented**. Only the `MemoryStore` trait interface exists
> (no implementations). See [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Design Principle

The number one cause of failure in AI systems is **memory pollution** — models drowning in irrelevant context or forgetting critical information. kxai solves this with a strict multi-layer memory hierarchy.

## Memory Hierarchy

```
┌─────────────────────────────────────────────────┐
│          1. Global Memory (Repository)           │
│  coding rules · repo structure · architecture    │
│  ─────────────────────────────────────────────── │
│  Read-only at rest · Shared across all agents    │
└─────────────────────────────────────────────────┘
                      │
                      ▼
┌─────────────────────────────────────────────────┐
│          2. Domain Memory (Lead Agent)           │
│  backend conventions · API contracts · schemas   │
│  ─────────────────────────────────────────────── │
│  Owned by domain lead · Inherited by workers     │
└─────────────────────────────────────────────────┘
                      │
                      ▼
┌─────────────────────────────────────────────────┐
│         3. Task Memory (Worker)                  │
│  target module · direct dependencies             │
│  ─────────────────────────────────────────────── │
│  Created fresh per task · Discarded on complete  │
└─────────────────────────────────────────────────┘
                      │
                      ▼
┌─────────────────────────────────────────────────┐
│       4. Ephemeral Context (Current Execution)   │
│  current reasoning · intermediate state          │
│  ─────────────────────────────────────────────── │
│  LLM context window · Discarded after response   │
└─────────────────────────────────────────────────┘
```

## Layer Details

### 1. Global Memory

The foundational knowledge of the project. Changes rarely.

```
Storage: SQLite/Postgres (persistent)
Access: Read-only to all agents
Contents:
  - Repository structure (directory tree, module graph)
  - Coding conventions and style guides
  - Architecture decisions (ADR history)
  - Global configuration
  - Dependency manifests (Cargo.toml, package.json, etc.)
```

### 2. Domain Memory

Domain-specific knowledge owned by lead agents.

```
Storage: SQLite/Postgres (persistent)
Access: Read/write by domain lead, read-only by workers
Contents:
  - API contracts and interface definitions
  - Schema definitions
  - Domain-specific conventions
  - Cross-module dependency relationships
  - Past decisions (episodic memory for the domain)
```

### 3. Task Memory

Task-specific context assembled fresh for each task.

```
Storage: In-memory (snapshot)
Access: Exclusive to single worker
Contents:
  - Target files to modify
  - Direct dependency files (read-only)
  - Task specification and acceptance criteria
  - Relevant symbol definitions
  - Test files related to the change
```

### 4. Ephemeral Context

The current LLM context window. Managed per-invocation.

```
Storage: LLM context window
Access: Single inference call
Contents:
  - Current reasoning chain
  - Task-specific instructions
  - Relevant code excerpts (not full files)
  - Tool call results
```

## Memory Types by Function

Beyond hierarchy, memory is categorized by function. Each functional type has a concrete storage mechanism, access pattern, and lifecycle.

### Structural Memory

The codebase's physical and logical structure. Fully deterministic — never touched by AI.

| Aspect | Detail |
|--------|--------|
| **Contents** | Module graph, symbol table, import relationships, ownership hierarchy |
| **Source** | tree-sitter AST analysis (deterministic, not AI) |
| **Storage** | SQLite-backed index, incrementally updated on file change |
| **Access Pattern** | Random lookup by symbol or path. Pre-computed graph edges. |
| **TTL** | Persists across sessions. Invalidated when files change. |
| **Refresh** | Incremental re-parse (tree-sitter tracks edits). Full rebuild on demand. |

### Episodic Memory

Records of past events and outcomes. The system's "experience."

| Aspect | Detail |
|--------|--------|
| **Contents** | Past task outcomes, failure root causes, fix attempts, performance observations |
| **Source** | Event log + reasoning traces (from event sourcing) |
| **Storage** | SQLite append-only log, indexed by task kind + scope |
| **Access Pattern** | Similarity search: "has this pattern failed before?" Matched by task kind + code fingerprint |
| **TTL** | Retained indefinitely. Old entries archived after configurable period. |
| **Eviction** | LRU within retention window. Critical failures pinned. |

### Semantic Memory

High-level knowledge about coding style, architecture philosophy, and design tradeoffs.

| Aspect | Detail |
|--------|--------|
| **Contents** | Coding conventions, architecture decisions (ADR), design tradeoff records, naming conventions |
| **Source** | ADR documents, manual configuration, human-provided rules |
| **Storage** | SQLite + file-based markdown (ADRs). Version-controlled alongside code. |
| **Access Pattern** | Compiled into task-specific instructions at context assembly time. Not dumped raw. |
| **TTL** | Permanent. Updated only by human or explicit review. |
| **Refresh** | Manual — ADR updates require human approval. |

### Working Memory

The current task's active state. Ephemeral, high-capacity, fast-access.

| Aspect | Detail |
|--------|--------|
| **Contents** | Current reasoning chain, partial results, tool call outputs, task instructions |
| **Source** | Current agent execution context |
| **Storage** | LLM context window + agent-scoped in-memory store |
| **Access Pattern** | Sequential — built and consumed within a single task execution |
| **TTL** | Task lifetime. Discarded on task completion or failure. |
| **Refresh** | None — always created fresh per task. |

### Functional-to-Hierarchy Mapping

```
                    │ Scope-based Hierarchy (WHERE)
                    │
                    │  Global    Domain    Task    Ephemeral
──────────┼─────────┼─────────┼─────────┼────────┼─────────
Functional │Struc.  │  ✓      │   ✓     │   ✓    │
(yntax)   │Semantic│  ✓      │   ✓     │        │
(MEMORY)  │Episodic│         │   ✓     │   ✓    │
(kind)    │Working │         │         │        │   ✓
```

Memory is assembled by cross-referencing both axes:
1. **Functional type** determines what kind of information to retrieve
2. **Scope** determines which layer to retrieve it from

## Context Assembly

When a task is created, the system assembles the optimal context:

```
1. Resolve target files (from task spec)
2. Resolve dependencies (from code graph)
3. Load relevant global rules
4. Load domain conventions
5. Check episodic memory for related failures
6. Prune irrelevant context (dependency pruning)
7. Assemble into minimal task snapshot
```

The system explicitly **prunes** irrelevant context rather than dumping everything. This is critical for:
- Reducing token costs
- Improving LLM response quality
- Minimizing context pollution
- Enabling faster context assembly

## TTL and Eviction Policy

Each memory layer has explicit lifecycle management:

```
Layer         | TTL                  | Eviction               | Capacity
──────────────┼──────────────────────┼────────────────────────┼─────────
Global        | Permanent            | Manual only            | Unlimited
Domain        | Session (or manual)  | LRU, pinned entries    | 10MB
Structural    | Persistent           | Incremental update     | Unlimited
Episodic      | Configurable (7-90d) | LRU, critical pinned   | 100K entries
Semantic      | Permanent            | Manual only            | Unlimited
Task          | Task duration        | Immediate on complete  | 5K tokens
Ephemeral     | Single inference     | Immediate on response  | Context window
Working       | Agent lifetime       | On agent terminate     | 10K tokens
```

## Cache Strategy

Context that is expensive to assemble is cached across layers:

```
Cache layers:
  L1: In-memory HashMap (task duration)
  L2: SQLite (session duration, indexed by task kind + scope hash)
  L3: File-based (persistent, for structural/semantic memory)

Cache keys:
  - Task kind + target module hash
  - Symbol lookup queries (resolved paths)
  - Dependency graph subgraphs (serialized adjacency lists)
  - Context assembly output (assembled prompt prefix)

Invalidation:
  - Event-driven — relevant file-change events invalidate structural cache
  - TTL-based — episodic cache expires by age
  - Explicit — domain lead can flush domain cache
  - Generation counter — global version number bumped on structural changes

Cache coherence:
  - Strong for structural/semantic (reads always see latest commit)
  - Best-effort for episodic (some staleness acceptable)
  - None for working/ephemeral (always fresh)
```

## Context Assembly Algorithm

```
Input: Task, Scope, AgentType
Output: CompressedContext

1. Determine task scope:
   a. Target files (from task spec)
   b. Dependency files (from code graph, pruned by dependency analysis)
   c. Relevant symbols (from semantic index)

2. Load structural memory:
   a. Symbol definitions for relevant symbols
   b. Dependency edges for relevant modules
   c. Ownership boundaries

3. Load episodic memory:
   a. Query: tasks with similar scope + same domain
   b. Return: last 3 outcomes, failure reasons if any
   c. Prune: skip entries older than 30 days

4. Load semantic memory:
   a. Global coding rules
   b. Domain conventions
   c. Architecture constraints

5. Assemble task memory:
   a. Full content for target files
   b. Summaries for dependency files
   c. Type signatures for transitive deps only

6. Apply knowledge compression:
   a. Prune irrelevant context (relevance < threshold)
   b. Summarize verbose dependencies
   c. Stay within token budget (default: 4000 tokens)

7. Cache assembled context keyed by task kind + scope hash
   (cache skip on first assembly, hit on retries or similar tasks)
```

## Anti-Patterns

- Give every agent the full repository context
- Keep AI context across unrelated tasks
- Rely on the LLM to "remember" past decisions
- Share mutable memory between agents
- Load files that aren't directly relevant to the task

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Knowledge Compression](../operations/knowledge-compression.md) | How context is reduced for AI invocation |
| [Semantic Indexing](../operations/semantic-indexing.md) | Source of structural memory (symbols, graphs) |
| [Workflow](../core/workflow.md) | How memory feeds the context assembly step |
| [Glossary](../glossary.md) | Memory-related terminology |
