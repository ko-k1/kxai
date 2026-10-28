# AO5f: the TUI and GUI task views show risk, verification, and checks

Status: complete — 2026-10-28

## Goal

AO5e put each task's risk, verification state, and checks on the task
protocol and into `koteli-cli task status` / `task list`. The TUI and the
GUI read the same `TaskSummary` but drop them: their task lists show
state, and their detail panels show id, description, kind, state, and
created. After this slice both clients show the evidence as the CLI does.

## Today (checked in code)

- TUI: `view/tasks/list.rs` (columns ID, Session, Description, Kind,
  State, Created) and `view/tasks/detail.rs` (a fixed six-row info block
  of four lines); the summary comes from `task.list` via
  `TaskListState::detail_task`.
- GUI: `views.rs` `render_task_row` (state badge, description, session,
  …) and `render_task_detail` (header with description and state badge,
  then a metadata row).
- CLI: `query.rs` `check_value` formats a check as `status (message)`
  with the message on one line, cut at 200 characters.

## Scope

- In: `TaskCheck::line()` in `koteli_protocol` (the CLI's formatting,
  moved so three clients share it; the CLI calls it) and
  `TaskSummary::risk_label()` (`low` when absent); TUI list gains a
  Verification column, TUI detail gains a `Risk … Verification …` line and
  one line per check (the info block grows with them, bounded to 8 check
  lines); GUI list row gains the verification state, GUI detail metadata
  row gains risk and verification and a checks list under it; tests;
  docs.
- Out: new RPCs or refresh behavior (the views already re-read
  `task.list`), the dashboard (`/` SPA), colors per state beyond the
  theme's existing pass/fail/muted tones, persisting checks.

## Decision: which clients in this slice

- **A (recommended): TUI and GUI.** Both read the summary already; one
  shared formatter keeps the three clients saying the same thing. GUI
  rendering is not unit-testable here (GPUI), so it is covered by the
  shared helpers' tests and a build, not a screenshot.
- **B: TUI only.** Smaller; the GUI follows in its own slice.

## Changes

| File | Change and why |
|---|---|
| `crates/protocol/src/task.rs` | `TaskCheck::line`, `TaskSummary::risk_label`; tests |
| `apps/cli/src/commands/task/query.rs` | use `TaskCheck::line` (drop `check_value`) |
| `apps/tui/src/view/tasks/list.rs` | Verification column |
| `apps/tui/src/view/tasks/detail.rs` | risk/verification line, check lines, info block height from its lines; render test |
| `apps/gui/src/views.rs` | verification in the list row; risk, verification, checks in the detail (A only) |
| docs | `docs/core/adaptive-orchestration.md` (AO5e paragraph), `dev/gaps.md` (AO5), `dev/tasks.md`, `CHANGELOG.md` |

## Behavior and compatibility

Display only. No wire, persisted, config, or CLI-option change; the CLI's
output is unchanged (same formatter, moved). No migration guide.

## Tests

- protocol: `line` with and without a message, a newline flattened, a
  long message cut with `…`; `risk_label`.
- TUI: rendering the detail of a task with risk, state, and two checks
  shows them (read from the buffer `Terminal::draw` returns, L4); the list
  shows the Verification column.
- CLI: existing tests unchanged and passing.
- GUI: `cargo check`/clippy of `koteli-gui` (GPUI views have no render
  tests).

## Verification

Focused tests, the full gate, strict Clippy on latest stable; the
terminal acceptance skill if the TUI change touches terminal handling (it
does not: view code only).

## Risks and rollback

- A narrow terminal truncates the new column first (fixed 9 width);
  revert the branch.

## Approvals needed

None: no new file outside this plan, dependency, deletion, rename,
persisted schema, or migration guide.

## Progress log

- 2026-10-28 — drafted after #91 (AO5e merged). Next: agreement and the
  A/B decision.
- 2026-10-28 — agreed ("A"). Built on `feat/ui-task-evidence`. The CLI's
  formatter moved to `TaskCheck::line` with `CHECK_MESSAGE_MAX_CHARS`
  (its existing cut-message test still passes, so its output is
  unchanged). The TUI list column is headed `Verified` (10 wide, for
  `UNVERIFIED`); the detail's info block is sized from its lines. The GUI
  shows the state in each row and Risk, Verification, and a checks list
  in the detail. Verified: protocol `task::` 7 (1 new); CLI `task::` 4;
  TUI `the_detail_shows_the_system_evidence` (frame buffer, L4); GUI 42
  tests and strict Clippy; full gate (10 steps, rustc 1.99.1). No visual
  check of the GUI (GPUI views have no render tests).
