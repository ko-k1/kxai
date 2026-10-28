# AO2h: clients show the plan the system chose for a task

Status: complete — 2026-10-28

## Goal

The policy decides each delegated task's mode, its execution shape, and
its steps, and records why (AO2, AO3). Only the delegating chat sees that
decision: the delegation report's `Plan (by the system):` line.
`dev/gaps.md` (AO2) lists "showing the decision in clients" as missing.
After this slice, `koteli-cli task status`, the TUI's task detail, and
the GUI's task detail show each task's plan: mode, shape, steps, and the
rules that decided.

## Today (checked in code)

- `ApplicationBehaviorFactory` records each task's latest plan in
  `PlanLog`, a bounded in-process log of 1 024 tasks
  (`agent/plan_log.rs`). A retry's plan replaces the earlier one. Sub-tasks
  are built by the same factory, so each sub-task has its own plan.
- When the delegation settles it removes (`take`) the plans of the task and
  its sub-tasks (`coding_task.rs`). The comment there says the delegation
  is their only reader, so nothing is left for anyone else to read.
- `TaskService` builds each `TaskSummary` from the runtime's readings and
  has no access to plans. `DaemonApplication::new` already holds the
  factory.
- `TaskSummary` gained optional, skipped-when-empty evidence fields in
  AO5e. `TaskCheck::line` and `TaskSummary::risk_label` are the clients'
  shared wording (AO5f).

## Scope

In:

- A `TaskPlan` type in `koteli_protocol`: `mode`, `runs_as`, `steps` (each
  step's targets), `reasons`, and `unresolved`. `TaskSummary` gets an
  optional `plan` field, left out when absent.
- `TaskPlan::line()`, shared by every client. For example: `single (worker),
  1 step: [src/a.rs]; because: one writable target`, plus `; unresolved: …`
  when the rules left something undecided.
- `PlanLog::get`: a copy of the plan, leaving it in the log. The delegation
  uses it instead of `take`, so the bound alone evicts plans.
- `TaskService` reads `PlanLog` (wired in `DaemonApplication::new`) and
  fills `plan`.
- A Plan row in `koteli-cli task status`, and a Plan line in the TUI and
  GUI task details.
- Tests and docs.

Out:

- The gateway's rationale. It is model output, and the report already
  labels it as such. Clients show only what the system decided.
- Plans in the task lists (too wide).
- Plans after a daemon restart: tasks are not restored either.
- Journaling checks as events. This is noted below.

## Decision: which clients in this slice

- **A (recommended): CLI, TUI, and GUI details.** One shared formatter and
  one line or row per client, as AO5f did. The GUI is checked by build and
  Clippy only, because GPUI views have no render tests.
- **B: CLI only.** Smaller; the TUI and GUI would follow in their own slice.

## Changes

| File | Change and why |
|---|---|
| `crates/protocol/src/task.rs` | `TaskPlan`, `TaskSummary.plan`, `TaskPlan::line`; tests including the wire shape of an absent and a present plan |
| `crates/application/src/agent/plan_log.rs` | `get`; test |
| `crates/application/src/daemon/chat/coding_task.rs` | `get` instead of `take` (and the comment) |
| `crates/application/src/daemon/tasks.rs` | `with_plans`; `task_summary` fills `plan`; test |
| `crates/application/src/daemon/application.rs` | pass `behaviors.plans()` to `TaskService` |
| `apps/cli/src/commands/task/query.rs` | Plan row in `task status`; its test fixture, which lists every field, gains `plan` |
| `apps/tui/src/view/tasks/detail.rs` (A) | Plan line; render test |
| `apps/gui/src/views.rs` (A) | Plan line in the detail |
| docs | `docs/core/adaptive-orchestration.md`, `dev/gaps.md` (AO2), `dev/tasks.md`, `CHANGELOG.md`, `docs/vision/roadmap.md` |

Every other `TaskSummary` literal already ends in a struct update, so it
needs no change.

## Behavior and compatibility

- `task.list` and `task.get` gain an optional `plan` object. It is left
  out when absent and defaults when missing, so older clients and daemons
  keep working, as with AO5e's fields. A protocol test pins the shape.
- Plans now stay in the bounded log after their delegation settles,
  instead of being removed at once. That is at most 1 024 small records.
- No persisted format, config, or CLI-option change, so no migration
  guide.

## Tests

- Protocol: `line` for a single-step plan and for a split plan with
  unresolved items; JSON round-trip with and without `plan`.
- `PlanLog::get` leaves the plan in place.
- `TaskService`: a task with a recorded plan gets it in `get_task`; a task
  without one gets none.
- CLI: `task status` prints the Plan row.
- TUI (A): the detail shows the Plan line, read from the frame
  `Terminal::draw` returns (L4).
- The delegation and report tests and the benchmark still pass after the
  switch to `get`.

## Verification

Focused tests (`koteli-protocol`, `koteli-application`, `koteli-cli`,
`koteli`, and `koteli-gui` for A), the full gate, and strict Clippy on
latest stable.

## Risks and rollback

- A plan line can be long on a split task. Clients show the formatter's
  single line, and the TUI clips it to the panel's width. Reverting the
  branch undoes the change.

## Noted, not in scope

- No code publishes `BuildPassed`, `TestPassed`, `BuildFailed`, or
  `TestFailed`. So the state-delta check evidence (`state_delta::classify`)
  never fires, and checks never reach the live event stream.
- Mapping checks onto those variants misnames them; a failed Review would
  read "Build failed: Review".
- A new `Event` variant would break older clients' subscriptions, because
  `decode_frame` rejects an unknown frame as a `ProtocolViolation`. Fixing
  this needs clients that tolerate unknown events first, and is its own
  slice.
- `dev/gaps.md` AO5's "journaled checks (they are lost on a restart)" also
  overstates what journaling would fix: tasks themselves are not restored
  after a restart.

## Approvals needed

None: no new file outside this plan, no dependency, deletion, rename,
persisted schema, or migration guide. The new optional wire field follows
the compatibility rule's "add an optional field".

## Progress log

- 2026-10-28 — drafted after #93 (AO2g merged). Picked over journaling
  checks for the reasons noted above. Next: agreement and the A/B
  decision.
- 2026-10-28 — taken as A on "continue impl" (no explicit A/B answer).
  Built on `feat/task-plan-clients`. `TaskService::summary` adds the plan
  to `task_summary`'s result, so other callers are unchanged; the TUI and
  CLI show `-` without a plan, the GUI omits the line. Verified: protocol
  `task::` 8 (1 new); application `daemon::tasks`, `plan_log`,
  `coding_task` 60 (1 new); CLI `task::` 4; TUI
  `the_detail_shows_the_system_evidence` (frame buffer, L4); GUI strict
  Clippy; full gate 10 steps (rustc 1.99.1). No visual check of the GUI.
