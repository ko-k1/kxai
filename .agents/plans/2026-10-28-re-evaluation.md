# AO6c: re-evaluate a split task's plan when a sub-task fails on missed coupling

Status: complete — 2026-10-28

## Goal

The policy's grouping of targets is a prediction; when a sub-task's own
checks show it was wrong — the failure names a sibling's target — the
system re-plans instead of failing the whole task: the coordinator joins
the failed step with the steps it names into one sub-task and runs it once.
The trigger is evidence the runtime recorded, never an agent's opinion, and
the re-plan stays inside the parent's authority and skips no check
("Small Multi-Agent → Single for the coupled targets").

## Today (checked in code)

- `ApplicationBehaviorFactory::create_application_behavior` compiles the
  plan once per behavior; a sub-task always runs as a worker
  (`PolicyReason::ParentPlanStep`), and a retry rebuilds the same plan.
- `CoordinatorAgent::execute_inner` (`crates/agents/src/coordinator.rs`)
  polls child states only; any terminal non-merged child cancels every
  unfinished sibling and fails the coordinator (`ChildFailures`).
- A sub-task that fails validation retries up to `max_retries`, then ends
  `RetryExhausted`; the runtime keeps the failed attempt's checks, messages
  included (`RuntimeSnapshot::checks`, AO5b). Cargo's `TypeCheck` output
  names files as `src/b.rs:3:5`.
- Workers accept any number of targets (`validate_task_shape`); a child
  inside its parent's targets is admitted (AO4).
- The delegation report lists every child of the root's agents and takes
  the weakest child's verification state.

## Scope

- In: `koteli_core::re_evaluation` — the missed-coupling trigger and the
  joined step; the coordinator reads failed children's checks, re-plans at
  most once, logs `plan re-evaluated`; the report marks a superseded
  sub-task and leaves it out of the verification state and the failure
  lines; tests; docs.
- Out: escalation to Full Orchestrated (AO7), Single → split, widening
  targets (needs the root), re-evaluating on progress, budget, or new
  risks, LLM advice as a trigger, re-planning a fatal failure (the gate's
  refusal, a scope violation), more than one re-plan per task.

## Rules (deterministic)

- **Trigger**: a child ends `Failed` or `RetryExhausted`, its recorded
  checks have a failed one, and the failed checks' messages name a target
  of another step (a file target as a path, a directory target as a
  prefix of one). A cancelled child, a fatal failure, or a failure that
  names no sibling fails the coordinator as today.
- **Joined step**: the failed step's targets plus every named step's —
  merged or not. It partitions nothing new: every target was already the
  parent's.
- **Bound**: once per coordinator; a second failure fails it as today.

## Decision: what the other siblings do

- **A (recommended): keep running.** Only the named siblings that have
  not finished are cancelled; unrelated steps continue, and the coordinator
  waits for them and the joined sub-task.
- **B: start over.** Cancel every unfinished sibling and run every
  unmerged target as one joined step — simpler, but discards work that was
  not implicated.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/re_evaluation.rs` (new), `lib.rs` | `missed_coupling(failed_checks, steps, failed_step) -> Option<Vec<usize>>` (the named steps); `joined_step(&[PlanStep], indices) -> PlanStep`; `ReEvaluation { failed, named, joined }` with `Display` for the log |
| `crates/agents/src/coordinator.rs` | `ChildTaskRuntime::task_checks(&[TaskId])` (snapshot-backed, like `task_states`); build one child per step through a shared function so the joined child gets the same context, budget, profile, and permissions; on a failure, re-plan once when the trigger holds (decision A or B), else fail as today; the output's reasoning names the re-plan |
| `crates/application/src/daemon/chat/coding_task.rs`, `coding_task/report.rs`, `coding_task/tests.rs` | a failed child whose every target a merged child covers reads `superseded by a re-planned sub-task`, is left out of the weakest-state computation and the failure lines, and the report adds `Plan re-evaluated: [src/a.rs] failed naming src/b.rs; joined [src/a.rs, src/b.rs]` |
| docs | `docs/core/adaptive-orchestration.md` (Runtime adaptation, What exists today), `docs/agents/worker-agent.md` (its coordinator section on child failure), `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

A split task whose sub-task fails on a sibling's file now runs one more
sub-task instead of failing; everything else fails as before. One extra
worker run per re-planned task, bounded by the coordinator's own budget and
deadline. `ChildTaskRuntime` is a workspace-internal trait; no wire,
persisted, config, or CLI change; no migration guide.

## Tests

- core: the trigger table — names a sibling file, names a sibling
  directory's file, names only its own targets, no failed check, a passed
  check's message naming a sibling (ignored); `joined_step` keeps order and
  targets once.
- agents: a child failing with checks naming a sibling yields one joined
  child with both targets and the parent's context, the unrelated sibling
  keeps running (A), and the coordinator merges; a second failure fails it;
  a failure naming no sibling fails it as today.
- application: a superseded child reads as superseded, the root reads
  merged with the joined child's state, and the re-plan line appears.

## Verification

Focused tests, full gate, strict Clippy on latest stable, and a live check
with live-check-delegation in a scratch Cargo workspace (`cargo` on the
daemon's PATH) where `src/a.rs` calls a function in `src/b.rs` and a stub
copy renames it in every file a worker sees: the `src/b.rs` sub-task fails
`TypeCheck` naming `src/a.rs`, the daemon logs `plan re-evaluated`, and the
joined sub-task merges both.

## Risks and rollback

- A compiler message can name a file for reasons other than coupling (a
  warning in a sibling); only failed checks count, and the join is bounded
  to once.
- A retry-exhausted child already spent its retries; the join costs one
  more worker run.
- Revert the branch.

## Approvals needed

One new file (no deletion or rename), no dependency, persisted schema, or
migration guide.

## Progress log

- 2026-10-28 — drafted after #79 (AO4b/AO6b merged). Next: agreement and
  the sibling decision.
- 2026-10-28 — agreed ("go ahead A"). Built on `feat/re-evaluation`.
  Corrected while building: `TypeCheck` is a hard check, so a compile
  error is a fatal `Failed`, not `RetryExhausted`; the trigger therefore
  takes either state, and excludes a refused `CompletionGate` by name
  instead of excluding fatal failures (a scope violation records no
  checks, so it never triggers). Several failures re-plan only when the
  first one's named steps cover the rest. The report finds superseded
  sub-tasks from targets alone (a joined step strictly contains them), so
  no new field crosses the runtime. Verified: core `re_evaluation` 3;
  agents `coordinator` 15 (3 new); application `coding_task` 1 new report
  test; workspace tests all pass; full gate (10 steps, strict Clippy on Rust 1.99.1, latest stable). Not verified
  live: the scratch Cargo workspace setup for the live check was declined
  by the user, so the re-plan path runs only in the coordinator tests with
  scripted child states and checks.
