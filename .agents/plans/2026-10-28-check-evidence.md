# AO5b: the runtime keeps each task's check results as evidence

Status: complete — 2026-10-28

## Goal

A delegated task's report says which checks the system actually ran on the
change and how each ended — passed, failed, or skipped and why — read from
the runtime, not from an agent. A non-Rust change that merged on content
checks alone says so (`TypeCheck` skipped: no Cargo.toml).

## Today (checked in code)

- `TransactionalWorkflowDriver::complete_task`
  (`crates/infrastructure/src/workflow.rs`) gets a `ValidationReport` whose
  `results` name each check (`UTF-8`, `SourcePolicy`, `Semantic`,
  `TypeCheck`, `Lint`, `Tests`) as passed, failed, or skipped with a message.
- `WorkflowResult::Committed(CommitId)` drops them on success; on failure the
  runtime keeps only the failed ones as reason strings in `TaskFailed`.
- No code publishes `BuildPassed`/`TestPassed`/`BuildFailed`/`TestFailed`;
  they carry no task id and cannot say "skipped".
- `RuntimeSnapshot` is in-process only (never serialized); the delegation
  report already reads its outcome from it. Tasks are never pruned from the
  runtime.

## Scope

- In: carry check results through `WorkflowResult::Committed`; the runtime
  records each task's results from its latest attempt and serves them in
  `RuntimeSnapshot`; the delegation report adds a `Checks (run by the
  system):` line per task or sub-task; tests; docs.
- Out: a journaled check event (a wire change; clients that do not know a
  variant fail the frame decode), verification states (`VERIFIED`, … — AO6),
  showing checks in the TUI/GUI/CLI, `ChangeProposed` evidence (it carries
  file bytes), a persistent store.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/workflow.rs` | `Committed { commit: CommitId, checks: Vec<ValidationResult> }`, so a success keeps what was checked |
| `crates/infrastructure/src/workflow.rs` | return `report.results` with the commit; tests updated |
| `crates/core/src/runtime/{mod,outcome}.rs` | a `task_checks` map filled on both workflow outcomes (latest attempt wins, so a retry that passed replaces the failed run); `RuntimeSnapshot::checks(task_id) -> &[ValidationResult]`; scripted test workflows updated |
| `crates/application/src/daemon/chat/coding_task.rs`, `coding_task/report.rs`, `coding_task/tests.rs` | `TaskReading` and `ChildReading` carry their checks from the same snapshot; the report adds `Checks (run by the system): `TypeCheck` passed; `Tests` skipped (no Cargo.toml: not a Rust workspace)` for the task, or per sub-task as `[src/a.rs] …`; messages truncated |
| docs | `docs/core/adaptive-orchestration.md`, `docs/core/workflow.md` (what the workflow returns), `docs/agents/conversational-agent.md`, `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

The tool result gains one `Checks` line (per sub-task for a split task).
`WorkflowResult` and `RuntimeSnapshot` are workspace-internal Rust APIs; no
wire, persisted, config, or CLI change, and no migration guide. Memory grows
by one small vector per task, on the same lifetime as the task map.

## Tests

- infrastructure: a committed result carries every check the pipeline
  reported, skipped ones included.
- runtime: the snapshot serves a merged task's checks; a failed attempt
  followed by a passing retry serves the passing run's checks.
- application: a merged report lists passed and skipped checks with the
  reason; a split report lists each sub-task's; a task with no recorded
  checks has no `Checks` line.

## Verification

Focused tests per crate, full gate, strict Clippy on latest stable, and a
live check with live-check-delegation on two `.rs` targets without
`Cargo.toml`: the result shows `TypeCheck` skipped with its reason.

## Risks and rollback

A long failure message bloats the report; messages are cut at 160
characters. Revert the branch.

## Approvals needed

None: no new dependency, deletion, rename, persisted schema, or migration
guide.

## Progress log

- 2026-10-28 — drafted after #76 (AO5a merged). Next: agreement.
- 2026-10-28 — agreed ("go ahead"). Built on `feat/check-evidence`.
  `ValidationResult` gained `PartialEq, Eq` so readings stay comparable. A
  workflow error clears the task's checks, so an earlier attempt's never
  reads as the latest. Verified: runtime 21 (1 new), infrastructure
  workflow 6 (1 strengthened), `coding_task` 40 (2 new, 1 extended); full
  gate (10 steps, strict Clippy on Rust 1.99.1, latest stable). Live, with
  live-check-delegation on `[src/lib.rs, src/util.rs]` without
  `Cargo.toml`: both children merged and the result read `Checks (run by
  the system): [src/lib.rs] `UTF-8` passed, `TypeCheck` skipped (no
  Cargo.toml: not a Rust workspace), … `Semantic` passed; [src/util.rs] …`
  beside the two commits.
