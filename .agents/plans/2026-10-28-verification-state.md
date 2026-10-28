# AO6a: the system assigns each task a verification state

Status: complete — 2026-10-28

## Goal

Every validated task gets a verification state the system derives from the
checks it recorded (AO5b) — never from an agent's report — and the
delegating chat sees it: a merge on content checks alone reads `PARTIAL`,
not as verified. Optionally, a high-risk task may not merge below
`VERIFIED` (decision below).

## Today (checked in code)

- `RuntimeSnapshot::checks(task_id)` holds each task's results from its
  latest validated attempt; the report quotes them (`Checks (run by the
  system): …`) but draws no conclusion.
- Task states record execution (`Passed`, `Merged`), not verification. The
  verification model's result states (`docs/semantic/verification-model.md`)
  are design only.
- The workflow never reads `task.brief.risk`; AO1's only gate refuses a
  high-risk delegation without acceptance criteria.

## Scope

- In: `koteli_core::verification` — `VerificationState { Verified,
  Partial, Unverified, Failed }` and `assess(&[ValidationResult])`; the
  weakest state of a split task's children for its parent; the report's
  headline and a `Verification:` line; a runtime log line per merged task;
  tests; docs. Optional gate (decision below).
- Out: `UNKNOWN`, `CONFLICT`, `STALE` (they need claims and world versions),
  checking acceptance criteria (text; the report says they were not checked
  by the system), runtime re-evaluation of the mode, independent review
  (AO7), showing the state in clients, persisting it.

## Rules (deterministic)

| Recorded checks | State |
|---|---|
| none | `UNVERIFIED` |
| any failed | `FAILED` |
| all passed, none skipped | `VERIFIED` |
| none failed, some skipped | `PARTIAL` (names the skipped checks) |

A split task's state is its weakest child's, ordered `FAILED` <
`UNVERIFIED` < `PARTIAL` < `VERIFIED`.

## Decision: the completion gate

- **A (recommended): report only.** Every task merges as today; the report
  and log state the verification. A high-risk task below `VERIFIED` adds
  `High-risk change merged without full verification: <skipped checks>`.
  No refusals; the gate lands with `approve:` grants (AO4b), so a human can
  accept an unverifiable high-risk change instead of it being blocked.
- **B: gate now.** The workflow refuses, as a fatal validation failure, a
  high-risk task whose checks would be below `VERIFIED`. Strict reading of
  "never skip mandatory verification for a high-impact task", but every
  high-risk change in a workspace without `Cargo.toml` (a `.sql` migration,
  an auth `.py` file) can then never be delegated.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/verification.rs` (new), `lib.rs` | state, `assess`, `weakest`, `Display` as `VERIFIED` … |
| `crates/core/src/runtime/outcome.rs` | log `task verification` with the state when a task merges or fails validation |
| `crates/application/src/daemon/chat/coding_task/report.rs`, `coding_task/tests.rs` | headline `merged (verification PARTIAL: TypeCheck, Lint, Tests skipped)`; `Verification:` line; the high-risk note; criteria marked "not checked by the system" when present |
| B only: `crates/infrastructure/src/workflow.rs` | refuse a high-risk task below `VERIFIED` |
| docs | `docs/core/adaptive-orchestration.md`, `docs/semantic/verification-model.md` (What exists today), `docs/core/workflow.md` (B only), `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

A: the tool result's text and the daemon log change; no refusals. B: also
refuses high-risk tasks below `VERIFIED`. Either way no wire, persisted,
config, or CLI change, and no migration guide.

## Tests

- core: the rules table; `weakest` ordering.
- application: merged with skipped checks → `PARTIAL` naming them; all
  passed → `VERIFIED`; a split task takes its weakest child; no checks →
  `UNVERIFIED`; high-risk below `VERIFIED` → the note (A) or a refusal (B).

## Verification

Focused tests, full gate, strict Clippy on latest stable, and a live check
with live-check-delegation on two `.rs` targets without `Cargo.toml`: the
result reads `PARTIAL`.

## Risks and rollback

`PARTIAL` on every non-Rust merge may read as alarming; the line names
exactly what was skipped. Revert the branch.

## Approvals needed

None for A or B: no dependency, deletion, rename, persisted schema, or
migration guide. B is a behavior change that refuses work.

## Progress log

- 2026-10-28 — drafted after #77 (AO5b merged). Next: agreement and the
  gate decision.
- 2026-10-28 — agreed: plan A, report only. Built on
  `feat/verification-state`. `render` takes the task's `TaskBrief` instead
  of its risk, so the report sees the criteria. The live check found a
  split task naming each skipped check once per child; `weakest` now names
  each once (test added). Verified: `verification` 3, `coding_task` 41
  (1 new, 4 extended); full gate (10 steps, strict Clippy on Rust 1.99.1,
  latest stable). Live, with live-check-delegation on `[src/lib.rs,
  src/util.rs]` without `Cargo.toml`: all three tasks merged, the result
  read `merged: its change is committed (verification PARTIAL).` and
  `Verification (by the system): PARTIAL (skipped: TypeCheck, Lint,
  Tests)`, and the daemon logged `task verification … state=PARTIAL` per
  task.
