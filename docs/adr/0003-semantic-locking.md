---
title: ADR 0003: Semantic Locking over File-Level Locking
tags: [adr, decision, locking, semantic, consistency]
related: [../core/consistency-model.md, ../operations/semantic-indexing.md]
glossary: [Semantic Lock, Semantic Conflict, File-Level Lock, Lock Granularity]
priority: recommended
reading_order: 6
---

# ADR 0003: Semantic Locking over File-Level Locking

Status: **Future — deferred design; not implemented** as of 2026-09-21.

**Date:** 2026-05-11

## Context

Traditional version control detects conflicts at the file/line level. In AI-driven development, conflicts occur at the **meaning level** — an API schema change, a trait definition modification, or an ownership domain violation — even when no file lines overlap.

We needed a locking mechanism that understands code semantics.

## Decision

If semantic analysis becomes a supported capability, evaluate **semantic
locking** at trait, interface, schema, and ownership boundaries. This record
does not authorize treating the current experimental semantic crate or the
declared lock event variants as a working lock manager.

```rust
// AuthService trait is locked by Worker #42
SemanticLock {
    resource: "AuthService" (Trait),
    holder: AgentId("backend-worker-42"),
    ttl: Duration::from_secs(300),
    mode: LockMode::Exclusive,
}
```

## Rationale

- AI agents routinely break interfaces without touching the same file — semantic locks catch this
- Rust's trait system and strict type checking make semantic boundaries explicit and machine-detectable
- Locks at the semantic level allow parallel work on unrelated modules (higher throughput than file-level)
- Semantic locks enable dependency-aware scheduling ("this task depends on AuthService" → "must wait until AuthService lock is released")
- The lockable resource hierarchy (Trait > Interface > Schema > Module > File) maps to code ownership

## Consequences

- Positive: Catches meaning-level conflicts that git merge would miss
- Positive: Enables safe parallel editing of different functions in the same file
- Positive: Deadlock detection is possible since we know which agents hold which semantic resources
- Negative: Requires tree-sitter-based semantic analysis to determine lock boundaries
- Negative: Lock granularity must be carefully tuned (too coarse = no parallelism, too fine = overhead)
- Mitigation: Start with trait/interface level, add finer granularity as needed

## Lock Levels

| Level | Example | Visibility |
|-------|---------|------------|
| Trait | `UserRepository` | Global |
| Interface | `auth::Service` | Module |
| Schema | `User { email }` | Global |
| Domain | `backend/api/*` | Ownership-based |
| Module | `src/auth/` | File-system based |

## Implementation

No implementation phase is scheduled. `koteli-semantic` is quarantined as an
experimental, non-publishable workspace crate; parser/index/query/cache
operations return explicit `NotImplemented` errors and production packages
cannot depend on it.

## Related documents

- [Consistency model](../core/consistency-model.md)
- [Semantic indexing](../operations/semantic-indexing.md)
