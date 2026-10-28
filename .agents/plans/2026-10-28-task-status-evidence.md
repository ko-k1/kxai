# AO5e: `task status` shows a task's risk, verification state, and checks

Status: complete — 2026-10-28

## Goal

The system's evidence about a task reaches the human outside the chat
that delegated it. Today only the delegation report states the risk, the
verification state, and the check results; `koteli-cli task status`
shows id, description, kind, state, session, and parent, so a human
looking at a task later (or at one another chat delegated) cannot see
whether it merged on `VERIFIED` or `PARTIAL`, or why it failed. After
this slice the task protocol carries them and the CLI shows them.

## Today (checked in code)

- `koteli_protocol::TaskSummary` (`crates/protocol/src/task.rs`) is what
  `task.list` / `task.get` return; built by `task_summary`
  (`daemon/tasks.rs`) from the runtime's `Task` only.
- The runtime keeps each task's check results in memory
  (`RuntimeSnapshot::checks(task_id)`); `verification::assess` derives
  the state from them. They are not persisted, so a restarted daemon has
  none.
- `Task.brief.risk` (level and factors) is on the task.
- `RuntimeTaskApi::tasks` returns tasks only; tests fake it.
- No protocol fixture pins `TaskSummary`; the compatibility rule asks for
  added optional fields.

## Scope

- In: `TaskSummary` gains optional `risk` (level, omitted when low),
  `verification` (state, omitted when the task has no checks), and
  `checks` (`TaskCheck { name, status, message }`, omitted when empty) —
  all `serde(default)`, skipped when empty; `RuntimeTaskApi` returns each
  task's checks with it; `task status` prints Risk, Verification, and one
  row per check; tests including an old-shape JSON decode; docs.
- Out: the TUI and GUI task views, persisting checks across restarts,
  a split parent's aggregate (each sub-task shows its own; the parent
  has no checks of its own — the delegation report keeps the aggregate,
  which needs its supersede logic), the plan and gateway in the
  protocol.

## Decision: `task list` too?

- **A (recommended): status and list.** `task status` shows everything
  above; `task list` gains a `Verification` column (the state, `-` when
  none), so a glance at the list shows which merges were not `VERIFIED`.
- **B: status only.** The list stays as it is; the evidence is one
  command away.

## Changes

| File | Change and why |
|---|---|
| `crates/protocol/src/task.rs` | `TaskSummary.risk`, `.verification`, `.checks`; `TaskCheck`; tests: old JSON decodes with them empty, empty ones are not serialized |
| `crates/application/src/daemon/tasks.rs` | `RuntimeTaskApi::tasks` yields each task with its checks; `task_summary` fills the new fields; tests |
| `apps/cli/src/commands/task/query.rs` | status rows (and the list column under A); tests |
| other `TaskSummary { … }` literals (`crates/graph`, `apps/cli` tests) | `..` the new empty fields |
| docs | `docs/core/adaptive-orchestration.md` (AO5), `dev/gaps.md` (AO5), `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md`, the CLI's command reference if it lists status fields |

## Behavior and compatibility

Additive wire change: an old client ignores the new fields, a new client
reading an old daemon sees them empty (`-`). No persisted, config, or
RPC-method change; no migration guide. Checks are lost on a daemon
restart, so an older task shows `-` for verification.

## Tests

- protocol: a pre-change `TaskSummary` JSON decodes; a summary without
  evidence serializes without the new keys; one with evidence round-trips.
- application: a task with recorded checks summarizes its state and
  checks; a high-risk task its risk; a task with none leaves them empty.
- cli: status prints the Risk, Verification, and check rows, and `-`
  without them; (A) the list's Verification column.

## Verification

Focused tests, the full gate, strict Clippy on latest stable, and a live
`koteli-cli task status` against a test daemon (stopped by its saved PID
with SIGTERM, L1/L13).

## Risks and rollback

- Long check messages widen the status table: messages are cut at 200
  characters there. Revert the branch.

## Approvals needed

None beyond agreement: an additive optional wire field, no new
dependency, deletion, rename, persisted schema, or migration guide.

## Progress log

- 2026-10-28 — drafted after #90 (AO2f merged). Next: agreement and the
  A/B decision.
- 2026-10-28 — agreed ("A"). Built on `feat/task-status-evidence`.
  `RuntimeTaskApi::readings` (defaulted to no checks, so the fakes keep
  compiling) reads tasks and checks from one snapshot. `TaskSummary`
  derives `Default`, so the twelve test literals in graph, CLI, TUI, and
  GUI take `..Default::default()`. Live check replaced: tasks come only
  from chat delegation (ADR-0012) and the offline provider does not
  delegate, so a live `task status` would show "not found"; instead the
  project-mode daemon test (`bootstrap.rs`) now reads non-empty checks
  and a verification state through `get_task` from a real runtime.
  Verified: protocol 41 + 6 compatibility (1 new); `daemon::tasks` 7
  (1 new); CLI `task::` 4 (status rows, cut message, list column); the
  daemon test; full gate (10 steps, strict Clippy on rustc 1.99.1, latest
  stable).
