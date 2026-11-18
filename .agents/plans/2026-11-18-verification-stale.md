# I-033 S4: a merged task whose committed files changed shows STALE

Status: complete — 2026-11-18

## Goal

A merged task whose committed files have changed since its commit shows
`STALE` in `task status`, `task list`, and the clients, with the state it
earned and the files that changed
([design](../../docs/semantic/verification-model.md#recommended-shape), decision 4).

## Scope

- In: `koteli-core` (task record, runtime, verification), `koteli-protocol`
  (task summary), `koteli-application` (task service, bootstrap), the CLI,
  TUI, and GUI task detail, docs, changelog, trackers.
- Out: re-running checks on a stale task; staleness through code-graph
  dependents (only the files the task committed count); `SUPERSEDED`; the
  gate and the delegation report, which read the state at or before the
  commit and so never see `STALE`.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/execution/task_record.rs` | Optional `committed: Vec<CommittedFile>` (path, content hash or none for a delete) within record version 1, `#[serde(default, skip_serializing_if = "Vec::is_empty")]`, as `plan` was added (I-021); `TaskRecord::finished` takes it. |
| `crates/core/src/runtime/{outcome,mod,lifecycle}.rs` | `handle_committed` keeps each `ChangedFile` (path, hash) per task; `RuntimeSnapshot::committed(task)` exposes them; the finished and interrupted records save them; `with_previous_tasks` restores them, as it restores checks. |
| `crates/core/src/verification.rs` | Pure `stale(committed, current) -> Vec<String>`: the committed paths whose current hash differs or is gone. No I/O. |
| `crates/protocol/src/task.rs` | `TaskSummary.verification` may be `"STALE"`; new optional `verification_detail: Option<String>` ("was VERIFIED; changed since: src/a.rs"), `#[serde(default, skip_serializing_if = "Option::is_none")]`; a fixture pins both. |
| `crates/application/src/daemon/tasks.rs`, `daemon/bootstrap.rs`, `daemon/application.rs` | `TaskService::with_repository`; for each `Merged` task with committed files, read their current content through the repository (project path policy), hash, and overlay `STALE` plus the detail. An unreadable file (other than not found) keeps the earned state and says why in the detail. |
| `apps/cli/src/commands/task/query.rs`, `apps/tui/src/view/tasks/detail.rs`, `apps/gui/src/views.rs` (+ `model.rs` if the row is built there) | Show `verification_detail` under `Verification` when present. |
| `docs/semantic/verification-model.md`, `docs/core/adaptive-orchestration.md`, `docs/core/task-system.md` (if it documents the record), `dev/gaps.md`, `CHANGELOG.md`, `dev/now.md`, `dev/tasks.md` | Current state, the record field, the wire field. |

## Behavior and compatibility

- `task status`, `task list`, and the clients show `STALE` for a merged task
  whose committed file was changed or deleted since, by anything (a later
  task, a chat turn, an outside edit).
- Persisted (approved by the user 2026-11-18): the optional `committed`
  field. A record without it decodes and is written exactly as before; an
  older daemon refuses a record that has it (`deny_unknown_fields`), as with
  `plan`. No version bump, no migration guide: nothing existing changes.
- Wire (approved by the user 2026-11-18): the optional
  `verification_detail` field and the new `"STALE"` value; clients print the
  string they get, so older ones show `STALE` without the detail.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A record round-trips its committed files; a record without them encodes as before | unit (`task_record`) | round-trip test / bare-record encoding unchanged |
| An old record decodes; a record with `committed` is refused by a decoder without the field | unit | old-record fixture decodes / unknown-field refusal pinned |
| A commit keeps its files in the snapshot; a restart restores them | runtime | `RuntimeSnapshot::committed` after a commit / after `with_previous_tasks` |
| `stale` names changed and deleted files only | unit (`verification`) | table: unchanged, changed, deleted, delete-then-absent |
| The service overlays `STALE` with the detail; an unchanged task keeps its state | application, fake repository | `task status` summary / unchanged and unreadable cases |
| The wire field is optional and named `verification_detail` | protocol fixture | serialize with and without |
| The clients show the detail | TUI and GUI model tests, CLI output | detail row present / absent |

Each seen failing first.

## Verification

Focused `cargo test` per package, the full gate, then a scratch daemon: task A
merges `VERIFIED`; an outside edit changes A's file; `task status A` shows
`STALE` and the detail; after a daemon restart it still does; `task list`
shows `STALE`, timed with many merged tasks listed.

## Risks and rollback

- `task list` hashes every listed merged task's committed files on each call;
  measured in the live check, and bounded to `task status` if it is slow.
- A record with `committed` cannot be read by an older daemon; rolling back
  the binary needs those records removed or the field stripped.

## Approvals needed

- Persisted schema: the optional task-record field — approved 2026-11-18
  ("Approve both").
- Wire: the optional `verification_detail` field — approved 2026-11-18.

## Progress log

- 2026-11-18 — Plan drafted from the accepted design and the code
  (`TaskRecord::finished`, `handle_committed`'s `ChangedFile`,
  `TaskService::summary`); the user approved both format changes. Next: build,
  tests first.
- 2026-11-18 — Built: record field, runtime keep/save/restore, `stale()`,
  `verification_detail` with `TaskSummary::verification_line`, the
  `TaskService` overlay, CLI/TUI/GUI details. Every new test seen failing
  first; affected suites green; live: `STALE (was VERIFIED; changed since:
  src/d.rs)` after an outside edit, kept across a restart, cleared when the
  edit was undone; `task list` 191 ms. Deviation: one shared
  `verification_line` helper instead of per-client formatting. UNVERIFIED:
  GUI detail on screen. Gate after `cargo clean` (disk at 4.8 GB free): Clippy refused an eighth `DaemonApplication::new` argument, so the repository comes from `WorkspaceService::base`; gate then passed, rechecked live.
