# AO6d: re-assess risk from the files a change actually writes

Status: complete — 2026-10-28

## Goal

A change's risk is assessed from what it writes, not only from what it was
allowed to write. A task delegated on a directory (`src/`) is only
"elevated" (broad scope) today, so a change under it that writes
`src/auth/session.rs` or `db/migrations/0002.sql` merges with no
independent review and no completion gate. Before such a change commits,
the system re-assesses risk from the changed paths; a new high-risk factor
puts the change through the same review and gate a high-risk delegation
gets. This is the "new risks" re-evaluation trigger of the runtime
adaptation section.

## Today (checked in code)

- `task_risk::assess(task)` reads `task.writable_paths()` once at
  delegation; a `/`-ending target raises only `BroadScope` (elevated).
- Chat delegation turns an existing directory target into its `/` form
  (`coding_task.rs` `with_directory_form`), and `enforce_task_scope` lets
  the change write anything under it.
- `TransactionalWorkflowDriver::complete_task` (`infrastructure/src/workflow.rs`)
  knows the changed paths before it calls the validation pipeline (which
  wraps the reviewer) and the completion gate; both decide "high risk"
  from `task.brief.risk.level`.
- AO7c lets a high-risk task with no criteria be reviewed on its
  `[security]` / `[persisted format]` checks, so a re-assessed task needs
  no criteria to be reviewed.

## Scope

- In: `task_risk::assess_changes(task, paths)` — the declared factors plus
  each changed path's factors, never lower than the declared level, each
  factor once; `complete_task` validates and gates a copy of the task
  carrying that assessment and logs a raise; the delegation report's
  high-risk merge warning also applies when the gate was asked; tests;
  benchmark scenario 10; docs.
- Out: re-delegating or re-planning on a raised risk, changing the risk
  rules, changing the stored task (the runtime and journal keep the
  declared brief), other triggers (budget, progress), a coordinator-level
  re-evaluation.

## Decision: what a newly high-risk change does

- **A (recommended): goes through review and gate.** The raised task is
  what validation and the gate see: the review runs on its criteria plus
  the specialist checks for the new factor, and below `VERIFIED` the
  delegating human is asked. Nothing is lost when the change is sound.
- **B: refused.** A change whose files are riskier than its delegation
  fails fatally with a message naming the file, and the chat must
  re-delegate naming it (so the AO1 criteria rule applies). Stricter, but
  discards good work and costs a whole new delegation.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/task_risk.rs` | `assess_changes`; tests |
| `crates/infrastructure/src/workflow.rs` | validate and gate the re-assessed task; `tracing::info!` when the level rose; tests: a broad-scope task writing an auth file asks the gate, one writing a plain file does not |
| `crates/application/src/daemon/chat/coding_task/report.rs` | the high-risk merge warning also when a `Gate` check is present; test |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | scenario 10: a directory target whose change writes an auth file is reviewed and gated |
| docs | `docs/core/adaptive-orchestration.md` (runtime adaptation, what exists, benchmark), `dev/gaps.md` (AO6), `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

(A) A directory-scoped change that writes a security-sensitive or
persisted-format file is now reviewed and, below `VERIFIED`, needs a
human's approval; today it merges unasked. File-scoped tasks are
unaffected (they can only write their declared targets, already
assessed). No wire, persisted, config, or CLI change; no migration guide.

## Tests

- core: changed paths add their factors; a declared high stays high; a
  plain changed file under a broad target leaves the level elevated; each
  factor once.
- infrastructure: broad target + auth file → gate asked once and the
  gate sees `High`; broad target + plain file → gate not asked.
- application: report warns on an approved merge whose declared risk was
  elevated; benchmark scenario 10 row: reviewed, gate asked, merged on
  approval, with the review's criteria count as it states.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable.

## Risks and rollback

- More human questions for directory-scoped work touching sensitive files:
  intended; the question names the file through the task's factors.
  Revert the branch.

## Approvals needed

None: no new file outside this plan, dependency, deletion, rename,
persisted schema, or migration guide.

## Progress log

- 2026-10-28 — drafted after #88 (AO7c merged). Next: agreement and the
  A/B decision.
- 2026-10-28 — agreed ("A"). Built on `feat/changed-file-risk`. The
  report's risk line also says when the written files raised the risk
  (seen from a `Review` or `CompletionGate` check under a lower declared
  risk), since it otherwise read "elevated" for a gated change. Benchmark
  scenario 10 is reviewed on its two `[security]` checks (`2 of 2`); the
  benchmark now expects criteria + 2 per reviewed merge and asserts only
  the directory row says it was raised. Verified: `task_risk` 5 (2 new);
  workflow 12 (2 new); `coding_task` 50; the benchmark's ten rows pass;
  full gate (10 steps, strict Clippy on rustc 1.99.1, latest stable).
