# A parent ends its sub-agents and answers for their output (Roadmap 4.1 R3)

Status: complete — 2026-10-29

## Goal

Close Roadmap 4.1's last two items: a sub-agent's lifecycle is tied to its
parent's attempt, and the parent answers for its sub-agents' output in the
delegation report.

## Today (checked in code on master ab17ca1)

- Only an explicit cancel cascades to children (`runtime/cancel.rs`); a
  failed, timed-out, or retried attempt removed its agents and left their
  unfinished children running, free to commit for an attempt that was over.
- `verification_of` (`coding_task/report.rs`) took only the children's
  checks when a task had children, so a directory implementer's own file
  went unweighed.
- The delegation collected children by the agents it saw running, so a
  sub-agent's own children never appeared.
- A failed parent's report said only "Sub-tasks marked merged are
  committed; the rest are not."

## Scope

- In: cancel an ended attempt's unfinished children; descendants through
  `Task.parent`; verification and checks from the task's own checks too
  unless its sub-tasks took all its targets; name the files sub-tasks
  committed when the task did not merge; tests; docs.
- Out: one commit for a parent and its children (children commit to the
  base repository on their own; a consistency-model change).

## Changes

| File | Change |
|---|---|
| `crates/core/src/runtime/{cancel,outcome}.rs` | `cancel_children_of` cancels the unfinished children of removed agents; every `handle_task_failure` path that ends an attempt calls it |
| `crates/application/src/daemon/chat/coding_task.rs` | `read_task` also takes tasks that `descends_from` the delegated task |
| `crates/application/src/daemon/chat/coding_task/report.rs` | `covered`, `verification_of(settled, targets)`, `checks_line` with own checks, `partial_output_line` |
| docs | adaptive orchestration (AO4, AO6a), workflow, roadmap 4.1, gaps, tasks, changelog |

## Behavior and compatibility

New cancellations (children of a failed or retried attempt) and a stricter
verification for a spawning parent. No wire, persisted, or config change.

## Decisions

1. Cancel the children of a retried attempt too, so they never race the
   next attempt. Agreed.
2. Keep a merged child's commit when its parent fails and report its files.
   Agreed.

## Progress log

- 2026-10-29 — drafted after #96; agreed ("go ahead"). Built on
  `feat/parent-owns-children`. While building, the report's `Checks` line
  also gained the task's own checks when they count, so the evidence
  matches the verdict (seen missing in the first live run). Verified: a
  runtime test where the parent's attempt errors, is rejected, and is
  retried after starting a child that merges and one that waits (the
  waiting one ends `Cancelled`, the merged one stays `Merged`; fails with
  the cascade disabled); report tests for a directory parent's own skipped
  check (`PARTIAL` beside a `VERIFIED` child; fails with the own-checks rule
  disabled), its `Checks` line, a failed task whose sub-tasks merged
  nothing, the renamed partial-output line, and `descends_from` for a
  grandchild; full gate (10 steps, strict Clippy) on Rust 1.99.1 (latest
  stable). Live, with live-check-delegation and a stub whose directory
  worker spawns `src/parser.rs` and writes a `src/lib.rs` that the source
  policy rejects: the child merged, the parent failed, and the report said
  `Committed by sub-tasks: src/parser.rs; nothing else of this task
  landed.`, `Checks … [src/] … SourcePolicy failed …; [src/parser.rs] …`,
  and `Verification (by the system): FAILED (failed: SourcePolicy; …)`.
  The live run cancelled no child (it had merged); the cancellation is
  covered by the runtime test only.
