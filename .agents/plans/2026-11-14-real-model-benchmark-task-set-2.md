# I-024 S3 — task set 2 on koteli's history, and a recorded run

Status: complete — 2026-11-14

## Goal

`KOTELI_BENCH_TASK_SET=2 cargo test -p koteli-application orchestration_benchmark_live -- --ignored --nocapture`
replays six past multi-file koteli changes against the profile `~/.koteli`
configures: each on a scratch checkout of its parent commit, with the real
code graph, the real `CommandValidationPipeline` (typecheck and lint), and the
scripted human. One recorded run under a $1.00 cap, with its `TaskStats`
stated against S6's question in adaptive orchestration
([design](../../docs/core/adaptive-orchestration.md#recommended-shape-option-a-with-task-sets-1-and-2)).

## Decisions (user, 2026-11-14)

- Repository: koteli itself; six changes: 58c1b5f, 549a46e, b039064, 6c44e97,
  0b5d6f9, 027d8a6 (2 to 7 Rust files each, one crate to four). Targets are
  each change's Rust files; the description is its commit message.
- Validation: typecheck and lint, no tests (a workspace `cargo test` exceeds
  the 120 s warm check limit).
- Budget: `KOTELI_BENCH_BUDGET_USD=1.00`.

## Scope

- In: test code under `crates/application/src/daemon/chat/coding_task/benchmark/`;
  `docs/core/adaptive-orchestration.md`; `dev/` trackers.
- Out: production code; new dependencies, CLI commands, RPCs, config keys,
  persisted formats; the offline benchmark's expectations; ordered plan
  steps; threshold tuning.

## Changes

| File | Change and why |
|---|---|
| `benchmark.rs` | Split the harness: a `Workspace` (repository, inner validation, optional code graph and change check, turn root) and a `Delegation` (name, description, targets, criteria, human) go to one `delegate` function; `harness(scenario, models)` builds the seeded in-memory workspace and reads the scenario's files after. Offline rows unchanged. |
| `benchmark/history.rs` (new) | Task set 2: the six changes as a fixture table; `checkout` (`git archive <commit>^` extracted into a scratch directory, no `.git`, nothing written to the repository's git metadata); the validation config (typecheck and lint only); a warm-up that builds the dependencies once into the slot's target directory before any model call; the workspace for one change (filesystem repository with its store beside it, `CommandValidationPipeline` with a warm slot under `target/bench-slot`, code graph, change check, staging). |
| `benchmark/live.rs` | `KOTELI_BENCH_TASK_SET` (1 default, or 2); refusal when a change's commit or target is missing; rows keyed by name and quality instead of a `Scenario`; quality for task set 2 is merged and `VERIFIED`. |
| `docs/core/adaptive-orchestration.md` | Evaluation and the design's status: task set 2 built, how to run it, and the recorded run's numbers against S6's question. |
| `dev/gaps.md`, `dev/now.md`, `dev/tasks.md` | AO8's row, S3's state, T-129. |

## Tests (written first, seen failing)

| Behavior | Boundary | Check |
|---|---|---|
| `checkout` extracts a commit's parent tree, and refuses an unknown commit | unit, a temporary git repository | `checkout_*` |
| A target missing from the parent tree is a refusal naming it | unit | `checkout_refuses_missing_target` |
| Task set 2's validation runs typecheck and lint, not tests | unit | `task_set_2_validation_*` |
| `KOTELI_BENCH_TASK_SET` picks 1 by default, 2 on request, and refuses anything else | unit | `task_set_*` |
| Offline benchmark unchanged | unit | `orchestration_benchmark` |
| Six changes run against the real model under $1 | live, ignored | the recorded run's output |

## Verification

Focused tests, the full gate, Clippy on latest stable, and the live run's
verbatim summary. CHANGELOG unchanged (test code only).

## Risks

- A cold koteli build (875 crates) inside a task's deadline: the warm-up
  builds before the clock starts; the deadline is raised with
  `KOTELI_BENCH_DEADLINE_SECS` if needed.
- ministral-3b may fail most tasks; the plan shape (mode, steps, joined
  targets) is decided before any worker call, so S6's split numbers still
  come out; staged-work numbers may be thin. Stated in the result.

## Progress log

- 2026-11-14 — Plan and decisions recorded.
- 2026-11-14 — Built; unit tests seen failing first. First live run stopped after 2 rows: task set 2 printed no reports, so the failure reason was invisible; added report printing under `KOTELI_BENCHMARK_REPORTS`. Recorded run: 18 of 18, $0.1442 of $1.00; 14 of 18 plans one coupled step, splits at most 2 steps, 0 re-plans; 51 of 64 attempts rate-limited (429). Found: an empty change commits and reports merged.
