---
title: Consistency model
tags: [consistency, transactions, conflict]
related: [scheduler.md, workflow.md, repository-model.md, ../operations/semantic-indexing.md]
glossary: [Snapshot, Change Proposal, Conflict Detection]
priority: required
reading_order: 5
---

# Consistency model

Status: **Current file-level behavior with Future semantic design** as of
2026-07-26.

## Current behavior

Workers receive a `WorkspaceRepository` with a private in-memory write overlay.
Tool writes do not mutate the base repository immediately. Reads first consult
the overlay, then fall through to the live base repository.

Before execution, the workflow captures the task-scoped base content and
hashes. A worker returns proposed file changes, which are checked against:

- the task's writable path/capability scope;
- the original content hash;
- the current base content;
- the exact materialized workspace used for validation.

Validation runs against the proposed overlay, not an unrelated base checkout.
A successful proposal is committed through the repository transaction path.
If the base content changed after the worker's original read, the proposal is
rejected rather than silently overwriting the newer file.

Filesystem multi-file commit preflights every operation, stages replacements,
keeps backups, installs changes, records the resulting snapshot, and restores
the previous state on ordinary in-process failures. This is failure-atomic for
handled errors, not a durable cross-process transaction log.

## Current guarantees

- agent-facing paths pass through the capability-aware project resolver;
- worker writes remain private until workflow validation and commit;
- expected-content hashes detect same-file concurrent modification;
- scoped snapshots and rollback restore files represented by the snapshot;
- runtime task transitions are single-writer and event broadcasts are
  observational;
- validation and commit refer to the same proposed workspace/change set.

## Current limits

- fallback reads are not a stable MVCC snapshot;
- there is no automatic rebase;
- there are no semantic, symbol, interface, or ownership locks;
- no cross-process/distributed transaction coordinator exists;
- no configurable Strong/Eventual/Causal consistency levels exist;
- empty-directory shape is not represented as a first-class snapshot value;
- a process crash can interrupt filesystem transaction cleanup.

## Future design

Semantic locking, stable versioned reads, automatic rebase, multi-level
conflict detection, distributed leases, and configurable consistency levels
remain **Future** product work. The experimental semantic crate is deliberately
disconnected and cannot supply these capabilities.

See [Repository Model](repository-model.md), [Security Model](security-model.md),
and [Semantic Indexing](../operations/semantic-indexing.md).

## Related documents

- [Scheduler](scheduler.md)
- [Workflow](workflow.md)
- [Repository Model](repository-model.md)
- [Semantic indexing](../operations/semantic-indexing.md)
