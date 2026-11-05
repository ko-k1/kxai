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
2026-11-05.

## Current behavior

Workers receive a `WorkspaceRepository` with a private in-memory write overlay.
Tool writes do not mutate the base repository immediately. Reads first consult
the overlay, then fall through to the live base repository.

A chat turn's overlay commits its own staged changes. Each change is based on
the version of its file the overlay last read from the base; a file the turn
never read is based on the version at its first write. The commit refuses a
change whose file no longer holds that version, so a turn that rewrites a file
from a stale read gets a merge conflict instead of erasing the newer edit. A
turn that reads the file again, for example after a task it delegated
committed to it, edits the newer version. The `bash` tool and command tools
run in a private copy of the workspace: taking the copy records nothing, and
a file the command changed or deleted is based on the bytes the command was
given, so its change commits unless the file moved on after the copy.

Before execution, the workflow captures the task-scoped base content and
hashes. A worker returns proposed file changes, which are checked against:

- the task's writable path/capability scope;
- the original content hash;
- the current base content;
- the exact materialized workspace used for validation;
- the files the worker read and did not change, which must still hold the
  version it last read.

A task worker's change is checked against what it read, not only what it
wrote: the overlay records the hash of each file read from the base, and the
workflow compares the files the worker left unchanged with them before
validation and again right before the commit, the second time under a lock
every commit through the workflow holds. When one changed or is gone, the
attempt fails a hard `reads_unchanged` check that is not fatal, so the task
is retried within its retries; the next attempt is told which files to read
again. When nothing else failed, that attempt continues the stale one from its
checkpoint (its conversation and edits) instead of starting over, unless a
file it edited changed too
([execution runtime](execution-runtime.md)). Chat turns keep committing on
the files they wrote.

A running task does not wait for its own commit to learn this. When a task
commits, the runtime looks at each other task whose worker is still at work
and finds the changed files its overlay read, or based a change on, at a
version other than the one committed. Each such worker gets the files and the
committing task in its mailbox, and they join its next model turn (or keep it
working if it was about to finish) with an instruction to read them again; its
running attempt records them, which `task status` shows as `stale:`, and the
runtime publishes `TaskStale`. A worker that reads them again bases its change
on the newer version and passes `reads_unchanged`; one that does not still
fails it.

The same commit also reaches tasks that read only a file depending on a
changed one. The runtime asks the task code graph which indexed files name a
changed `.rs` file (the `module_graph` dependents: a `use` or qualified path
leading to it) and tells each worker that read such a file, unchanged, and has
not read the changed file at its committed version: the notice names the read
file, the changed file, and the line of the edge, and asks the worker to read
the changed file and check that its change still fits. The attempt records
the edges, which `task status` shows as `affected: y.rs:3 uses x.rs`, and
`TaskStale` carries them. They are advice only: a dependent read never fails
`reads_unchanged`.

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

- fallback reads are not a stable MVCC snapshot: a task worker's stale reads
  are detected at its commit and retried, not prevented;
- a resumed worker's reads from before the restart are not checked, nor are
  files read only by a command in its private copy;
- only a task's commit tells running tasks that their reads went stale: a
  chat turn's commit or an edit outside the daemon does not;
- dependents are one hop of the Rust module graph, at file level, from the
  index as it stands when the commit lands (it is not refreshed first):
  files that depend through another file, through traits or macros, or that
  are not Rust, and an index not built yet, give no notice;
- a chat turn's commit, or an edit outside the daemon, can land between the
  last read check and a task's commit;
- a chat turn's change is checked against the last version the turn read, not
  the version its model reasoned from: a later read moves that version
  forward;
- there is no automatic rebase;
- there are no semantic, symbol, interface, or ownership locks;
- no cross-process/distributed transaction coordinator exists;
- no configurable Strong/Eventual/Causal consistency levels exist;
- empty-directory shape is not represented as a first-class snapshot value;
- a process crash can interrupt filesystem transaction cleanup.

## Future design

**Future.** The current optimistic check generalizes from file bytes to the
world an agent reasoned about ([ADR-0010](../adr/0010-semantic-world-direction.md)):

- **Versioned world.** State changes advance a world version; an agent records
  the version, entity versions, assumptions, and evidence it reasoned against.
- **Validate before commit.** A proposal commits only if those preconditions
  still hold — today's original-content hash is the byte-level special case.
  Otherwise the runtime re-observes, then rebases or replans; it does not
  retry blindly.
- **Explicit conflict.** Contradicting evidence produces a `CONFLICT` state,
  never silent last-write-wins for semantic claims.
- **Dependency-aware invalidation.** A change suspends or replans only the
  work that depends on what changed, instead of stopping everything.

See [Semantic Consistency](../semantic/semantic-consistency.md) and
[Cognitive Transaction](../semantic/cognitive-transaction.md). Semantic locks
([ADR-0003](../adr/0003-semantic-locking.md)), stable snapshot reads,
distributed leases, and configurable consistency levels also remain Future.
The semantic crate now serves the syntactic code graph
([ADR-0007](../adr/0007-syntactic-code-graph.md)); it resolves no types and
supplies none of these capabilities.

See [Repository Model](repository-model.md), [Security Model](security-model.md),
and [Semantic Indexing](../operations/semantic-indexing.md).

## Related documents

- [Scheduler](scheduler.md)
- [Semantic Consistency](../semantic/semantic-consistency.md) (Future)
- [Workflow](workflow.md)
- [Repository Model](repository-model.md)
- [Semantic indexing](../operations/semantic-indexing.md)
