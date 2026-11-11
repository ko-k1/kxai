# I-012 S3 — a coordinator's steps land as one commit

- **Status**: complete
- **Task**: T-101 ([now](../../dev/now.md), design: [one commit per split task](../../docs/core/adaptive-orchestration.md#one-commit-per-split-task-design), decision 1: coordinator steps in a later slice)

## Goal

A coordinator's steps no longer commit one by one. Each step's accepted
change is staged (S2's `StagingRegistry`); once every current step merged,
the coordinator proposes their staged changes as its own change, so one
validation, review, gate, and commit cover the whole split task. A step
that fails, or a combined change that fails validation, lands nothing.

## Scope and non-goals

In: `CoordinatorAgent` steps, including a re-plan's joined step (a
superseded step's staged change is dropped). Out: keeping staged steps
across a coordinator retry (decision 3: it re-runs them), resuming a
coordinator mid-run (it re-plans, as today), crash atomicity.

## File changes

| File | Change |
|---|---|
| `crates/agents/src/coordinator.rs` | `with_staging(registry)`: expect each step (and a joined step) before submitting it; once all current steps merged, take their staged changes as the output's `changes`; forget every submitted step on any exit |
| `crates/application/src/agent/factory.rs` | passes the factory's registry to the coordinator |
| `crates/application/src/daemon/chat/coding_task/report.rs` | a task whose current sub-tasks staged their change counts its own checks in the verification state (they cover the combined change) |
| docs: `adaptive-orchestration.md`, `workflow.md`; `dev/gaps.md`, `dev/now.md`, `dev/tasks.md`, `CHANGELOG.md` | Current behavior |

## Behavior and compatibility

No wire or persisted change. The coordinator's commit now runs the full
workflow on every step's files: one more validation (and, for an elevated
or high-risk task with criteria, one more review call; for a high-risk one
below `VERIFIED`, the gate may ask again). A cross-step break the separate
step validations missed now fails the task.

## Tests

- agents: a coordinator whose steps stage proposes their changes; a failed
  step leaves nothing staged or expected; a superseded step's change is not
  proposed; without staging the output stays empty.
- application: factory end to end: one step fails → project unchanged, no
  `CommitAccepted`; both pass → both files in one commit; a combined
  validation failure → project unchanged. Report: a coordinator with staged
  steps counts its own failed checks.

## Verification

Focused tests, a live delegation of two uncoupled `.rs` targets (stub
model, real cargo), then the gate.

## Progress log

- 2026-11-11: plan written; S3 started under I-012's approval.
- 2026-11-11: built as planned. Coordinator unit tests (staged steps proposed, failed step leaves nothing expected, superseded step left out, no staging → no change); factory end to end (step fails, combined change fails, all pass) seen failing without the coordinator's staging (the passing step landed alone; 3 commits instead of 1, the coordinator's own empty one included); report counts the coordinator's own checks.
- 2026-11-11: live, stub model, real cargo, three targets → coordinator of three steps: broken `src/c.rs` → a and b merged staged, c failed, project unchanged, 0 `CommitAccepted`, report "staged … discarded"; all valid → three files, 1 `CommitAccepted`, checks line led by the combined `[src/a.rs, src/b.rs, src/c.rs]` checks, `VERIFIED`.
- UNVERIFIED live: a re-plan's joined step under staging (unit-tested only), and the review or gate asked again at a high-risk coordinator's commit.
