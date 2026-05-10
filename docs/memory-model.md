# Memory Model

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

Beyond hierarchy, memory is categorized by function:

### Structural Memory
- Module graph and import relationships
- Symbol table and type definitions
- Ownership hierarchy (which agent owns which resources)
- **Source**: tree-sitter AST analysis, not AI

### Episodic Memory
- Past failures and their root causes
- Previous fix attempts and outcomes
- Performance observations
- **Source**: Event log and reasoning traces

### Semantic Memory
- Coding style preferences
- Architecture philosophy
- Design tradeoff history
- **Source**: ADR documents and manual configuration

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

## Cache Strategy

Context that is expensive to assemble is cached:

```
Cache layers:
  L1: In-memory (task duration)
  L2: SQLite (session duration)
  L3: File-based (persistent)

Cache keys:
  - Task kind + target module hash
  - Symbol lookup queries
  - Dependency graph subgraphs

Invalidation:
  - Event-driven (relevant events trigger cache invalidation)
  - TTL-based (ephemeral to persistent)
```

## Anti-Patterns

**Don't:**
- Give every agent the full repository context
- Keep AI context across unrelated tasks
- Rely on the LLM to "remember" past decisions
- Share mutable memory between agents
- Load files that aren't directly relevant to the task
