# I-012 S2 — implementer sub-tasks land with their parent's commit

- **Status**: complete
- **Task**: T-100 ([now](../../dev/now.md), design: [one commit per split task](../../docs/core/adaptive-orchestration.md#one-commit-per-split-task-design), option B, decisions accepted 2026-11-11)

## Goal

A sub-task started by `spawn_subtask` no longer commits to the project. Its
validated change is staged into its parent's work and lands with the
parent's one commit; a parent that fails lands nothing.

## Scope and non-goals

In: implementer sub-tasks (`spawn_subtask`), at any depth. Out: coordinator
steps (S3), keeping staged work across a parent's retry, a new task state,
crash atomicity, a child retried alone with `task retry` (it commits to the
project as today: the parent that would receive it is gone).

## File changes

| File | Change |
|---|---|
| `crates/core/src/staging.rs` (new), `lib.rs` | `StagingRegistry`: `expect(child)`, `stage(task, changes) -> bool`, `take(child)`, `forget(child)`; `STAGED_CHECK` |
| `crates/core/src/repository.rs` | `WorkspaceRepository::stage(&[FileChange])`: puts a sub-task's validated change in the overlay, keeping the version the sub-task based it on |
| `crates/core/src/workflow.rs` | `WorkflowResult::Staged { checks }` |
| `crates/core/src/runtime/outcome.rs` | `Staged` merges the task like `Committed`, without `CommitAccepted` or stale-read notices |
| `crates/infrastructure/src/workflow.rs` | `with_staging(registry)`: after every check, the review, and the gate, an expected task's change is staged, not committed, with a passed soft `Staged` check |
| `crates/agents/src/worker/spawn.rs` | registers the child before submitting it; on `Merged`, takes the staged change into the parent's overlay and change list; says it lands with the parent's commit |
| `crates/agents/src/worker/{events,mod,context}.rs`, `crates/agents/src/lib.rs` (if needed) | a staged-writes queue the observer drains into the `ChangeTracker` after `spawn_subtask`, so the parent's commit and checkpoint carry the staged files |
| `crates/application/src/agent/factory.rs` | one registry shared with the workflow driver; wires the overlay and queue into `SpawnSubtask` and the worker |
| `crates/application/src/daemon/bootstrap.rs` | builds the registry and passes it to both |
| `crates/application/src/daemon/chat/coding_task/report.rs` | staged sub-tasks are not "Committed by sub-tasks" |
| docs: `adaptive-orchestration.md`, `workflow.md` if it states the old behavior; `dev/gaps.md`, `dev/now.md`, `dev/tasks.md`, `CHANGELOG.md` | Current behavior |

## Behavior and compatibility

- No wire or persisted change: no new event, task state, or checkpoint
  field. The sub-task's attempt timing records `Committed` as today.
- `WorkflowResult` gains a variant (workspace-internal API, additive).
- The system writes staged files into the parent's overlay beneath its
  hand-off refusal; the parent still may not write them. The child's
  authority is inside the parent's, so the parent's commit stays inside
  its grants.

## Tests

- core: registry (expected task stages, unexpected does not, take once,
  forget); `stage` keeps the sub-task's base hash and a later commit check
  refuses a moved file; runtime: `Staged` → `Merged`, no `CommitAccepted`,
  no `TaskStale`.
- infrastructure: an expected task's accepted change leaves the project
  unchanged and is in the registry with a `Staged` check; an unexpected
  one commits as before; a failed validation stages nothing.
- agents: `SpawnSubtask` takes the staged change into the overlay and the
  queue and reports it staged; a merged child with nothing staged is an
  error; the worker's output carries staged files.
- application: factory end to end with the offline runtime: child passes,
  parent fails → project unchanged and no child `CommitAccepted`; both
  pass → both files land in one commit. Report: a staged child is not
  listed as committed.

## Verification

Focused `cargo test` per package, the live delegation against the stub
model where it can script a `spawn_subtask` (else UNVERIFIED live), then
`python .agents/skills/verify-change/scripts/gate.py`.

## Risks

- A child finishing after its parent's attempt ended stages into a dead
  overlay: nothing lands, which is the intended direction.
- A parent's retry re-runs its children (accepted decision 3).

## Progress log

- 2026-11-11: plan written; S2 started under I-012's approval.
- 2026-11-11: built as planned, plus a staged-writes queue the worker drains into its `ChangeTracker` (its output and checkpoint come from tool calls, not the overlay). Unit tests in core, infrastructure, agents, application; each new end-to-end and runtime test seen failing with staging disabled.
- 2026-11-11: live, stub model driving `spawn_subtask`, real cargo validation (`RUSTUP_HOME`/`CARGO_HOME` must point at the real ones when `HOME` is a scratch dir): failing parent → project unchanged, no `CommitAccepted`, report "staged … discarded"; passing parent → both files, one `CommitAccepted`, `VERIFIED`. Full gate passed.
- UNVERIFIED live: a parent resumed from a checkpoint after a daemon restart keeping its staged files (follows from the checkpoint saving the change list; not run).
