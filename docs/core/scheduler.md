---
title: Scheduler
tags: [scheduling, orchestration, resource-management, dag]
related: [task-system.md, consistency-model.md, event-system.md, workflow.md]
glossary: [Scheduler, Task Graph, Priority]
priority: required
reading_order: 6
---

# Scheduler

Status: **Current** as of 2026-11-24.

The scheduler is a deterministic, in-memory queue owned by the runtime. It is
not a distributed planner and does not estimate semantic complexity or cost.

## Data structures

`koteli_core::scheduler::Scheduler` owns:

- a `BinaryHeap<ScheduledTask>`;
- sets for queued, running, capacity-yielding, and completed task IDs;
- a validated dependency `Dag`;
- one global maximum-concurrency value;
- each running task's writable targets and parent, and the queued tasks
  waiting on them.

Only queued tasks can enter the heap. Registration and queueing return
`SchedulerError`; invalid input does not partially register or schedule work.

## Registration rules

Dependencies must refer to tasks already registered in the same scheduler.
Duplicate IDs, self-dependencies, repeated dependencies, missing dependencies,
invalid graph edges, invalid queue states, and repeated scheduling are typed
errors.

This incremental rule plus DAG edge validation prevents a cycle from being
accepted. It intentionally does not support forward references in a batch
submission.

## Selection

Before each selection, queued priorities are recomputed from:

```text
(255 - task.priority) * 1000 + min(age_hours, 999)
```

Lower numeric task priorities therefore run first, while age gradually reduces
starvation. Creation time breaks equal-score ties in favor of older tasks.

`schedule_next` scans the heap for a queued task whose dependencies are all in
the completed set and whose writable targets overlap no running task's.
Ineligible entries are restored to the heap. Work is returned only while
capacity is available.

## Overlapping writes

Two targets overlap when they can name the same file: equal paths, a
directory target (`dir/`) and a path under it, or `.`
(`koteli_shared::task::targets_overlap`). A queued task whose targets overlap
a running task's stays queued until that task completes, fails, is cancelled,
or retries; the runtime publishes `TaskBlocked(task, [running task])` once
per wait. Without this, both tasks spent a full attempt and validation and
the repository refused the later commit (`MergeConflict`).

A task never waits on its own ancestors or descendants: a coordinator's
targets contain every child's, and its children run while it waits for them.
Tasks with no writable targets never wait. Time spent waiting is queue time,
which is not charged to a task's budget.

Under `kotelid` over a project on disk, each task also **locks definitions**
(I-056 S2): when it is first considered, the daemon reads each writable
`.rs` target and keeps the non-test definitions whose name or `Owner::name`
the task's description holds as a whole identifier
(`DefinitionLocks`, `ProjectDefinitionLocks`); a target naming none, not
Rust, or unreadable is locked whole. Two tasks on the same file do not wait
on each other when both lock definitions there and no definition is locked
by both; a directory target, a whole-file lock, or a shared definition waits
as above. A wrong guess costs a retry, not an edit: the commit's `entities`
check refuses a change whose touched definition moved on
([consistency model](consistency-model.md#definition-level-consistency-design-i-056)).
Locks are kept in memory with the queue.

## Dependency and capacity state

- `complete_task` releases a running slot and records dependency completion.
- `fail_task`, `cancel_task`, and `retry_task` release running capacity without
  marking dependencies complete.
- cancellation also removes queued entries.
- orchestration parents may yield their capacity while remaining visibly
  running so child work can use the bounded slot.

Task state transitions and dependent-task failure policy remain runtime
responsibilities; the scheduler stores only the queue/DAG execution view.

## Current limits

The current scheduler has:

- one process-local queue;
- one global concurrency limit;
- no domain/resource-class limits;
- no deadlines in priority scoring;
- semantic conflict detection only by definitions a description names (no
  dependents, no non-Rust definitions);
- no distributed leases or durable queue;
- no preemption beyond explicit cancellation/suspension paths.

Those are **Future** product capabilities, not implied by the current API.

## Verification

Tests cover invalid registration, cancellation, dependency readiness,
concurrency, capacity yielding, age recomputation, generated acyclic graphs,
overlapping writes (waiting, release on every end, ancestry exemption, one
announcement), and runtime integration for dependency release/failure and
shutdown.

See [Task System](task-system.md) for lifecycle ownership and
[Consistency Model](consistency-model.md) for the current file-level limits.

## Related documents

- [Task system](task-system.md)
- [Consistency model](consistency-model.md)
- [Event system](event-system.md)
- [Workflow](workflow.md)
