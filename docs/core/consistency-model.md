---
title: Consistency Model
tags: [consistency, locking, transactions, mvcc, conflict]
related: [../core/scheduler.md, ../core/workflow.md, ../core/repository-model.md, ../operations/semantic-indexing.md]
glossary: [Semantic Consistency, Semantic Lock, Transaction Model, MVCC, Consistency Level, Deadlock, Conflict Detection]
priority: required
reading_order: 5
---

# Consistency Model

> **⚠️ Aspirational design document.** Semantic locking, MVCC-style snapshots, 5-level
> conflict detection, and configurable consistency levels (Strong/Eventual/Causal) described
> here are **not yet implemented**. Current system uses basic file-level snapshot isolation
> without rebase or semantic conflict detection.
> Current workers have private write overlays and file-hash conflict checks,
> but reads still fall through to the live base repository; stable snapshot
> reads and rebase are not implemented. See
> [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Core Principle

The system prioritizes **semantic consistency over file consistency**.

Traditional version control detects conflicts at the line level. kxai detects conflicts at the **meaning level** — when a change breaks an interface, a trait contract, or an ownership boundary — even if no file lines overlap.

## Transaction Model

Every task execution follows a transaction-like lifecycle:

```
┌─────────────────────────────────────────────────────┐
│                  TASK TRANSACTION                    │
│                                                      │
│  BEGIN TASK                                         │
│    1. Read snapshot (isolated view of repository)    │
│    2. Modify isolated state (worker workspace)       │
│    3. Validate (typecheck, lint, test)               │
│    4. Commit request (propose change)                │
│                                                      │
│  Coordinator:                                        │
│    5. Conflict detection (semantic + syntactic)      │
│    6. Merge or reject                                │
│    7. On conflict → retry or escalate                │
│                                                      │
│  END TASK                                            │
└─────────────────────────────────────────────────────┘
```

### Properties

- Workers never modify the main branch directly
- All changes go through a commit proposal → validation → merge pipeline
- Rollback is always possible via snapshot restore
- Each transaction has a clear causal chain in the event log

## Semantic Locking

The most important difference from traditional source control. kxai detects and prevents meaning-level conflicts.

### Lockable Resources

```
Resource types that can be semantically locked:
  - Traits and interfaces (e.g., UserRepository trait)
  - Public API surfaces
  - Schema definitions
  - Module boundaries
  - Ownership domains
```

### Lock Semantics

```
AuthService trait is locked by BackendLead Worker #42
  → No other agent can modify AuthService
  → Other agents can request changes (message)
  → Other agents can read (snapshot)
  → Lock times out after TTL
  → Lock released on task completion or rollback
```

### Conflict Detection Levels

| Level | Detection | Example |
|-------|-----------|---------|
| Line-level | Git-like diff | Same file/line modified |
| Symbol-level | AST comparison | Same function modified in different files |
| Interface-level | Trait/type change detection | `UserRepo` trait changed → all implementors affected |
| Ownership-level | Domain boundary violation | Worker outside "auth" domain modified `AuthService` |
| Semantic-level | Meaning conflict | Frontend changed API schema Backend depends on |

### Conflict Resolution

```
On detected conflict:
  1. Auto-merge if possible (no semantic overlap)
  2. Queue for coordinator review (if cross-domain)
  3. Reject with clear reasoning (if irreconcilable)
  4. Notify affected agents
```

## MVCC-like Snapshots

Inspired by database Multi-Version Concurrency Control, each worker gets a **virtual repository snapshot** that provides:

- **Consistent read** — The worker sees a stable view of the codebase
- **Isolation** — Changes by other workers are invisible until committed
- **Snapshot creation** — Lightweight, copy-on-write where possible

```
Main Branch:    v1 ── v2 ── v3 ── v4
                              │
Worker A:                   v3 ── (proposed change)
Worker B:                   v3 ── (proposed change)

v4 is committed after A merges
  → B's snapshot is now stale
  → B must rebase their proposal on v4
  → Auto-rebase if no semantic conflict
```

## Consistency Levels

Different resources require different consistency guarantees.

```rust
enum ConsistencyLevel {
    Strong,     // Linearizable, all agents see same state
    Eventual,   // May diverge temporarily, converges
    Causal,     // Causally related events seen in order
}
```

### Assignment

| Resource | Level | Rationale |
|----------|-------|-----------|
| Public API schema | Strong | Breaking changes cascade everywhere |
| Trait definitions | Strong | All implementors must match |
| Private implementation | Eventual | No external contract |
| UI components | Eventual | Can diverge temporarily |
| Documentation | Eventual | Non-critical |
| Auth/security logic | Strong | Safety-critical |

## Consistency Rules

1. **Schema changes require consensus** — Any change to a public API schema or trait definition requires coordinator approval and notification of all dependents.

2. **Ownership is exclusive** — Only the owning agent (or domain lead) can make mutable changes to a resource. Others must request changes via messages.

3. **Validation gates are mandatory** — No change can be merged without passing the full validation pipeline (typecheck, lint, tests, security policy).

4. **Rollback must always be possible** — Every committed change stores the previous snapshot for immediate rollback.

5. **Deadlock detection** — If two agents hold locks that the other needs, the system detects the cycle and:
   - Rolls back the lower-priority task
   - Notifies the affected agents
   - Re-queues for retry

## Eventual Consistency with Local Speculation

Workers can operate with **optimistic concurrency** — assuming no conflict and proceeding speculatively. If a conflict is detected at commit time:

```
1. The change is rejected
2. The worker receives the updated snapshot
3. The worker retries with the new state
4. If retries exceed limit → escalate to human
```

This allows maximum parallelism while maintaining consistency guarantees for critical resources.

## Consistency Decision Rules

```
GIVEN a resource R and an agent A wanting to modify R:

IF R.consistency_level == Strong THEN
    REQUIRE semantic_lock(R, A, Exclusive)
    IF lock_acquired THEN
        A.execute()
        validate(A.changes)
        IF validation_passed THEN
            release_lock(R)
            commit(A.changes)
        ELSE
            release_lock(R)
            rollback(A.changes)
            A.retry() OR escalate()
        END IF
    ELSE
        A.wait(lock_timeout) OR A.suspend()
    END IF

ELSE IF R.consistency_level == Eventual THEN
    ALLOW optimistic_concurrency(A, R)
    A.execute()
    validate(A.changes)
    IF validation_passed THEN
        IF no_conflict(A.changes, R.current_state) THEN
            commit(A.changes)
        ELSE
            A.rebase_on(R.current_state)
            A.retry()
        END IF
    END IF

ELSE IF R.consistency_level == Causal THEN
    REQUIRE causal_context(A, R)
    A.execute()
    validate(A.changes)
    commit(A.changes)  # Causal ordering preserved by event log
END IF
```

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Scheduler](../core/scheduler.md) | Uses consistency for parallelism detection |
| [Workflow](../core/workflow.md) | Transaction lifecycle in end-to-end flow |
| [Repository Model](../core/repository-model.md) | Snapshot isolation support |
| [Semantic Indexing](../operations/semantic-indexing.md) | Source of semantic lock boundaries |
| [Glossary](glossary.md) | Consistency-related terminology |
| [ADR-0003](adr/0003-semantic-locking.md) | Decision record for semantic locking |
