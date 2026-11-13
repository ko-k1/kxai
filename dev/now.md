---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-13
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-021
- **Status**: approved (the user, 2026-11-13: "approve", with the recommended optional `plan` field in version 1 records)
- **Outcome**: a delegated task's compiled plan (mode, steps, reasons, complexity score and tier) is saved in its task record and comes back at the next `kotelid` start, so `koteli-cli task status` still shows it and `koteli-cli task stats` counts its mode, steps, and re-plans instead of `plan not kept`.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-017's recheck stands: only I-019 and I-020 merged since, and no design page behind those rows changed). The one Design row closest to actionable, [ordered plan steps (S6)](gaps.md#durable-execution-runtime), waits on `task stats` numbers that show long chains of coupled steps ([delivery slices](../docs/core/execution-runtime.md#delivery-slices)), and those numbers reset at every restart because plans live only in memory (`crates/application/src/agent/plan_log.rs:45`, `PlanLog`). That makes this a needed-dependency override among Partial rows: it lets the evidence for S6 build up, and it also brings back the complexity row after a restart ([model router limits](../docs/operations/model-router.md#what-exists-today)).
- **Source gaps**: [Evaluation (AO8)](gaps.md#adaptive-orchestration) ("plans are not kept across a restart … deferred: a persisted format change"); owning pages [execution runtime](../docs/core/execution-runtime.md#task-records-and-restart) and [adaptive orchestration](../docs/core/adaptive-orchestration.md#statistics-over-recorded-tasks-design).
- **Scope**: S1, the runtime saves each task's latest plan in its `TaskRecord` and `kotelid` gives a restored task its plan back, so `get_task`/`list_tasks` carry `plan` and `task stats` counts it; the execution runtime, interaction model, and model router pages, the AO8 gaps row, and a CHANGELOG entry.
- **Non-goals**: ordered plan steps themselves; the TUI and GUI showing the complexity score; keeping the event journal or the gateway's model rationale beyond what `PlanRecord` already holds; migrating existing records (they load as before, with no plan).
- **Decisions to make** (persisted format, so I ask before S1's code): the record shape. My recommendation: an optional `plan` field in version 1 records, read as absent when missing, so every existing record still loads. The cost: `decode` refuses unknown fields, so an older `kotelid` would refuse a record that has a plan (it logs the record and leaves it in place). The alternative is `record_version` 2, which an older daemon refuses in the same way and which adds a version path to keep. Either way a downgrade loses those tasks from the list until the upgrade returns.
- **First Vertical Slice**: S1: on a scratch daemon with the stub model, delegate a two-target task, restart `kotelid`, and `task status` still shows its plan and complexity while `task stats` counts its mode, with no `plan not kept`.
- **Dependencies**: none.
- **Verification**: unit tests seen failing first (record round trip with and without a plan, the pinned version 1 fixture still decodes, a restored task carries its plan); the live check above with [live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md); the full gate and Clippy on the latest stable.
- **Feedback checkpoint**: after S1, which also meets the exit criteria.
- **Feedback**: none yet.
- **Exit criteria**: a task's plan is shown and counted across a restart, live; older records still load; docs, gaps row, and CHANGELOG updated; feedback recorded.
- **Deferred**: ordered plan steps (decided from the numbers once they build up); the TUI and GUI complexity display.
- **Skipped candidates**: Design and Not Yet Documented as I-017 recorded them. Partial: the audit trail's longer retention (documented and configurable through `[events]`, not a defect), repeated-denial cap, tamper evidence, and approver identity (each needs a design); a cap on authenticated connections and a per-connection request rate (the token holder is the local user); publishing `ChangeProposed` and `CommitRejected` (observability only); tier escalation by default (an explicit `escalate` chain already covers it); I-019's and I-018's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A delegated task's plan is in its task record and comes back after a `kotelid` restart: unit tests seen failing first; live, `task status` shows the plan and complexity and `task stats` counts the task's mode, not `plan not kept`. | T-124 | done |

## Last closed

I-020 (refusals in a client's workspace reach the audit trail) closed
2026-11-13 on the user's word. S1 (T-123) gave `WorkspaceService` the
daemon's event bus, so each workspace opened with `workspace.open` records
its enforcer's and file tools' refusals (`capability`, `project_path`)
with the task and agent; the security model and the Audit trail row no
longer say task workers' refusals go unrecorded (they already were).
Verified by unit tests seen failing first and live on a scratch daemon: a
raw TCP client's refused `workspace.call`s were listed by `koteli-cli
audit` and an allowed read added nothing; gate and Clippy on Rust 1.100.0
passed (#254). Feedback: the user closed it after S1. Deferred: a link
refusal over `workspace.call` is not run live; who may call
`workspace.open`; the I-014 design evidence that says only chat turns
record is left as history.

## Overrides in force

None
