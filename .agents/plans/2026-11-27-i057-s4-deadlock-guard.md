# I-057 S4 — the wait-for graph and deadlock guard (plan)

Status: done — agreed 2026-11-27; built and seen live except the cycle-breaking (T-265).

Builds item 4 of the [scheduler design](../../docs/core/scheduler.md#domains-scoring-and-deadlock-design-i-057), as accepted: a guard proven by unit test (no cycle can form among scheduled tasks), and the waits made visible.

## Behavior

1. **Wait-for graph** (`koteli-core::scheduler`): each scheduling pass records why each queued task waits: `write` (an overlapping target or a shared definition lock), `domain` (its domain is full), or `dependency` (one edge per unmet dependency). `waits()` returns them, sorted.
2. **Guard**: after a pass, a cycle in that graph (depth-first, bounded by the number of queued tasks) is broken by naming its youngest task (the highest id: ids are time-ordered); `take_deadlocks()` hands `(task, cycle)` to the runtime, which fails it through the invariant-failure path (`deadlock: task-a waits on task-b waits on task-a`), cancelling its dependents as for any internal failure, and logs it.
3. **Seeing it**: the runtime snapshot carries the waits; a `task.waits` RPC returns `{ waits: [{task_id, waits_on, kind}] }`; `koteli-cli task waits` prints `task-… waits on task-… (domain)`, or `No task waits.`

## Files

`crates/core/src/{scheduler.rs, runtime/{dispatch,lifecycle,mod}.rs}`; `crates/application/src/daemon/{tasks.rs, application.rs}`; `crates/protocol/src/{task.rs, method.rs}`; `apps/kotelid/src/handler/dispatch.rs`; `crates/client/src/client.rs`; `apps/cli/src/commands/task/*` and `help_snapshot.txt` if the task subcommands are pinned; docs (scheduler, interaction model), `CHANGELOG.md`, trackers.

One new RPC and CLI subcommand (accepted in S1); no persisted change.

## Tests (each seen failing first)

Scheduler: waits of each kind are recorded and cleared when the task runs; a cycle injected through a test-only hook is found, its youngest task named, and the cycle listed; no cycle, no deadlock; the bound holds on a long chain. Runtime: a reported deadlock fails the task with the cycle in its error and cancels its dependents. Wire shape, CLI text. **Live**: a held worker and a second task on the same file: `koteli-cli task waits` shows `… waits on … (write)`; with `[scheduler.domains] "root" = 1`, `(domain)`; nothing waiting: `No task waits.` The cycle-breaking is UNVERIFIED live, since no cycle can be made through the daemon.
