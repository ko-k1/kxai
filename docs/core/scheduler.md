---
title: Scheduler
tags: [scheduling, orchestration, resource-management, dag]
related: [task-system.md, consistency-model.md, event-system.md, workflow.md]
glossary: [Scheduler, Task Graph, Priority]
priority: required
reading_order: 6
---

# Scheduler

Status: **Current — runs only with `[subagents] run_coding_task = true`
(I-098 S5): a daemon without it builds no scheduler** as of 2026-11-24.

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

Before each selection, queued tasks are re-scored from what the system knows
(I-057 S3, `ScoreParts`):

```text
(255 - priority) * 1000          explicit priority, still dominant
+ min(minutes queued, 600)       waiting
+ 50 per ancestor                depth: steps finish before their parents move on
+ 100 per dependent              tasks waiting on this one
+ 75 elevated / 150 high risk    what is at stake (brief.risk)
+ 500 within 10 min / 200 within 1 h of a deadline
```

The highest score runs first; ties go to the older task. Agents create every
task with priority 100 (ADR-0012), so in practice the other parts order the
queue. A queued task's `koteli-cli task status` shows a `Score` row with the
total and its non-zero parts (`155150: priority 155000, risk 150`; the wire
summary's optional `score`).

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

## Domain limits

A task's **domain** is the area of its first writable target
(`execution_plan::area_of`: a crate's directory, else the first path segment;
`root` for the project root's area, which includes a root crate's `src/`); a
task without one is never limited (I-057 S2). `[scheduler] domain_limit = N`
caps every domain and `[scheduler.domains] "<area>" = N` one of them (0: no
limit). A queued task whose domain already runs its limit waits as for an
overlapping write, `TaskBlocked` naming the domain's lowest-id running task,
and the daemon logs `the task waits: its domain is full` once with the
domain and its limit. A task yielding its capacity to its children, and the
task's own ancestors and descendants, do not count.

A domain can also be capped by what its tasks spent (I-073 S2,
[design](#domain-spend-limits-and-named-domains-design-i-073)):
`[scheduler.spend] max_tokens` and `max_usd` for every domain,
`[scheduler.spend.domains."<area>"]` the same keys for one (its own caps
replace every domain's), over `window_hours` (default 24). Each usage record
names its task's domain (`domain`, absent in records an older build wrote,
which count toward none). `run_coding_task` sums, for the delegated task's
domain, every token (`total_tokens`: the worker's, the gateway's, the
review's) and its priced cost of the records whose `finished_at` is in the
window, plus the finished attempts of the domain's unfinished tasks, and a
domain at or over a cap refuses the delegation before it is submitted:
`the coding task was refused: domain <d> spent <n> of <cap> tokens in the
last <h> h; it frees from <time UTC>` (when the oldest counted record leaves
the window). A task already admitted runs to its end. A usage log that
cannot be read refuses nothing. Not counted yet: the attempt a running task
is in, whose usage the runtime records when it ends.

Domains can be named by path prefix (I-073 S3):
`[scheduler.named_domains."<name>"] paths = ["src/auth/", …]`. A task's
domain is then the name whose prefix its first writable target starts with
on whole path segments (`src/auth` matches `src/auth/session.rs`, not
`src/authz/…`), the longest prefix winning where two overlap, else its area
as above (`NamedDomains`, held by the scheduler). The concurrency limit
(`[scheduler.domains] "<name>" = N`), the spend limit
(`[scheduler.spend.domains."<name>"]`), the wait log, and each usage
record's `domain` use the name. A name must be a word of letters, digits,
`-`, `_`, `.`, or `/`; a domain needs at least one path; a path may not hold
`..`; two names may not claim one prefix: each is refused at start. A
sub-task counts toward its own first target's domain, so a Tester's file
under `tests/` counts toward `tests`.

## Waits and the deadlock guard

Each scheduling pass records why each queued task waits (I-057 S4):
`write` (an overlapping target or a shared definition lock), `domain` (its
domain is full), or `dependency` (one per unmet dependency).
`koteli-cli task waits` (`task.waits`) lists them, `task-b waits on task-a
(domain)`, or `No task waits.` After each pass, including one with no free
slot, the scheduler looks for a cycle in those waits; one found names its
youngest task (ids are time-ordered), which the runtime fails through its
invariant-failure path with `deadlock: a waits on b waits on a`, cancelling
its dependents, each task reported once. No cycle can form among scheduled
tasks (only running tasks hold locks, and a running task never waits here),
so the guard is proven by unit tests with an injected cycle, not live.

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
- domain limits by count of running tasks only (no cost or token classes);
- a fixed-weight score (no learned or user-set weights);
- semantic conflict detection only by definitions a description names (no
  dependents, no non-Rust definitions);
- no distributed leases or durable queue;
- no preemption beyond explicit cancellation/suspension paths.

Those are **Future** product capabilities, not implied by the current API.

## Domains, scoring, and deadlock design (I-057)

**Accepted by the user 2026-11-27 (I-057 S1), with every decision below; domains and their limits built (S2, [below](#domain-limits)); the score built (S3, [selection](#selection)); the wait-for graph and its guard built (S4, [below](#waits-and-the-deadlock-guard)).**
Documents the two Not Yet Documented rows (domain resource limits, complex
priority scoring) and designs deadlock detection.

### Evidence

- **Every agent-made task scores alike.** Agents create every task
  (ADR-0012) with priority 100 and no deadline, so the score
  `(255 - priority) * 1000 + min(age_hours, 999)` orders the queue by age in
  whole hours, which is arrival order within an hour.
- **Areas already exist.** `execution_plan::area_of` gives a target's area
  (its crate directory, or its first path segment), which the Domain Lead
  groups steps by (I-052 S4).
- **One global limit.** `workers` caps all running tasks; nothing keeps one
  part of the project from taking every slot.
- **No cycle can form today.** Only running tasks hold write or definition
  locks; a running task never waits in the scheduler; dependency cycles are
  refused at registration; a task never waits on its own ancestors or
  descendants. A wait-for cycle among scheduled tasks is therefore
  unreachable, and a detector can only be a guard.

### Recommended shape

1. **Domains.** A task's domain is the area of its first writable target
   (`area_of`; the project root's area is `root`); a task with no writable
   target has none and is never limited. Children inherit nothing: each
   step's own targets give its domain.
2. **Domain limits.** `[scheduler] domain_limit = N` caps every domain
   (default 0: none), and `[scheduler.domains] "<area>" = N` caps one. A
   queued task whose domain is full waits like a write wait (logged once,
   `TaskBlocked` naming a running task of that domain), and is reconsidered
   when one of them ends.
3. **Priority score.** `score = (255 - priority) * 1000` (so an explicit
   priority still dominates) plus, from what the system knows: waiting
   (1 per minute queued, at most 600), depth (50 per ancestor, so steps
   finish before their parents' next steps), dependents (100 per task that
   depends on it), risk (75 elevated, 150 high), and deadline (500 within 10
   minutes, 200 within an hour). Each part is kept with the task; `task
   status` shows a queued task's score with its parts
   (`score 155712: priority 155000, waited 12, depth 50, risk 150, …`).
4. **Wait-for graph and deadlock guard.** The scheduler keeps who waits on
   whom (write and definition waits, domain waits, unmet dependencies). A
   check on each scheduling pass looks for a cycle; one found is broken by
   failing its youngest task with `deadlock: <task> waits on <task> waits
   on …`. `koteli-cli task waits` lists the current waits (and any cycle),
   so a stuck queue says why.

### Changes for the user to decide

- Config: `[scheduler] domain_limit`, `[scheduler.domains]`.
- Wire: optional `score` (total and parts) and `waiting_on` on a queued
  task's summary; a `task.waits` RPC and `koteli-cli task waits`.
- Behavior: queue order changes from arrival to score.

### Decisions (accepted 2026-11-27)

1. Domains from `area_of`, limits per domain and by default.
2. The score's parts and weights above, shown in `task status`.
3. The wait-for graph with a guard that breaks a cycle (proven by unit test,
   since no cycle can be made live), and `koteli-cli task waits`.


Tests cover invalid registration, cancellation, dependency readiness,
concurrency, capacity yielding, age recomputation, generated acyclic graphs,
overlapping writes (waiting, release on every end, ancestry exemption, one
announcement), and runtime integration for dependency release/failure and
shutdown.

See [Task System](task-system.md) for lifecycle ownership and
[Consistency Model](consistency-model.md) for the current file-level limits.

## Domain spend limits and named domains (design, I-073)

**Accepted by the user 2026-11-29 (I-073 S1), with every recommendation below. Decisions 1–5 built by S2, decision 6 by S3 ([domain limits](#domain-limits)), with one change: the longest matching prefix wins, not the first in the file, since the config map keeps no order.**

### Evidence

- A domain is its task's first writable target's area (`domain_of`,
  `crates/core/src/scheduler.rs`); `[scheduler] domain_limit` and
  `[scheduler.domains] "<area>" = N` cap how many run at once, and a full
  domain's task waits on a running task of it (`WaitKind::Domain`, shown by
  `koteli-cli task waits`).
- What a finished task spent is in the usage log (`usage.jsonl`,
  `UsageRecord`: each attempt's tokens and priced cost, `finished_at`); a
  record names no targets, so its domain cannot be recovered from the log.
- A running task's spend so far is in the runtime's attempt timing.

### Decisions

1. **Units and window.** `max_tokens` (every model token the task spent:
   worker, review, gateway) and `max_usd` (the same priced by the model price
   table; unpriced tokens count only toward `max_tokens`), over a rolling
   window, `window_hours` (default 24).
2. **Spend sources.** Finished tasks: usage records whose `finished_at` is in
   the window, counted toward the domain the record names. Running tasks:
   what their attempts spent so far. Sub-tasks count toward their own domain.
3. **A spent domain refuses new delegations**, rather than holding them in
   the queue: `run_coding_task` answers `refused: domain <d> spent <n> of
   <limit> tokens in the last 24 h; it frees from <time UTC>`, so the chat can
   tell the human at once. A task already admitted runs to its end, its own
   budget bounding it, and its retries are part of it. A queued wait with no
   task to wait on would hold the delegating turn for hours and show no
   blocker in `task waits`.
4. **Config** (compatible additions): `[scheduler.spend]` `max_tokens`,
   `max_usd`, `window_hours` for every domain, and `[scheduler.spend.domains.
   "<domain>"]` the same keys for one; 0 or absent is no limit.
5. **The usage record names its domain**: an optional `domain` field, written
   by this build and absent in older records, which count toward no domain
   (a compatible addition to a persisted format; `usage_version` unchanged).
6. **Named domains.** `[scheduler.named_domains."<name>"] paths =
   ["crates/auth/", …]`: a task's domain is the first named domain whose
   path prefix its first writable target starts with, else its area as
   today; concurrency limits, spend limits, and `task waits` use the name.

### Decided

Decisions 1 to 6, accepted 2026-11-29, decision 5's persisted change (an
optional field) among them.

## Related documents

- [Task system](task-system.md)
- [Consistency model](consistency-model.md)
- [Event system](event-system.md)
- [Workflow](workflow.md)
