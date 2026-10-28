# AO8a: an offline benchmark task set for the orchestration

Status: complete — 2026-10-28

## Goal

Answer the open question "the benchmark task set AO8 measures against" with
a first, offline set: scripted scenarios run end to end through the real
chat delegation, policy, coordinator, runtime, workflow, review, gate, and
re-plan, and a scorecard of the metrics the Evaluation section names —
outcome, quality requirements met, missed critical errors (a planted defect
that merged), wrong mode selections, verification state, retries,
re-plans, model calls, human questions, and time. Models and humans are
scripted, so the benchmark measures the deterministic system around them,
not model quality, and it fails `cargo test` when orchestration regresses.

## Today (checked in code)

- No benchmark: `docs/core/adaptive-orchestration.md` lists the task set as
  an open question; the only benches are Phase 0 micro-benchmarks.
- A test can already drive a real `Runtime` through `run_coding_task` with
  `ChatApprovals`, a scripted human on the turn's channel, and
  `TransactionalWorkflowDriver` (`coding_task/tests.rs`,
  `a_high_risk_change_below_verified_…`).
- `SamplingBackend::think(Conversation) -> Response` sees the system
  prompt, messages, and tool definitions, so one scripted backend can play
  the worker (calls `write_file`), the reviewer, and the policy gateway.
- The policy decision is logged only; the factory computes it with
  `execution_plan::compile` on the submitted task (no code graph in tests).

## Scope

- In: a test-only benchmark under `coding_task/` (it needs the
  crate-private delegation types): scenarios, a scripted backend, a
  scripted human, a simulated `TypeCheck` that names the file a broken call
  is in, the scorecard, per-scenario expectations; a docs section saying
  what it measures and how to run it.
- Out: real models or providers, cost in money, a persisted results file,
  trend tracking across runs, a CLI command, tuning any policy threshold
  (later AO8 slices use this set to do that).

## Scenarios (first set)

| # | Scenario | Expected |
|---|---|---|
| 1 | one low-risk file | Single; merged; PARTIAL |
| 2 | two independent files | Small Multi-Agent; two sub-tasks merged |
| 3 | high-risk file, criteria met, human allows | Full Orchestrated; review passed; gate asked once; merged |
| 4 | high-risk, first attempt plants a defect the reviewer quotes, retry fixes it | merged on retry 1; defect absent |
| 5 | high-risk, planted defect the reviewer quotes on every attempt | failed after retries; defect never merged |
| 6 | high-risk, human denies | failed; discarded; nothing merged |
| 7 | split rename where one sub-task breaks its sibling's call | re-planned once; joined sub-task merged |

## Decision: where the benchmark lives

- **A (recommended): a test module in `koteli-application`.** Run with
  `cargo test -p koteli-application orchestration_benchmark -- --nocapture`
  to print the scorecard; it runs in the gate like every test.
- **B: a new `koteli-eval` workspace crate with a binary.** Room to grow
  into real-model runs, but a new workspace member, and the delegation
  types it needs are crate-private today (they would have to become
  public API).

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` (new, `#[cfg(test)]`), `coding_task.rs` (`mod`) | scenarios, `ScriptedModels` (worker / reviewer / gateway by system prompt and retry feedback), the scripted human, `SimulatedTypeCheck`, `Scorecard` with a printed table and per-scenario assertions |
| docs | `docs/core/adaptive-orchestration.md` (Evaluation: the set, its metrics, how to run; the open question answered), `dev/gaps.md` (AO8), `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

Test code and docs only; no production behavior, wire, persisted, config,
or CLI change; no migration guide. The gate's test step gains about a
second.

## Tests

The benchmark is the test: each scenario asserts its expected row, and the
scorecard asserts zero missed critical errors and zero wrong modes.

## Verification

`cargo test -p koteli-application orchestration_benchmark -- --nocapture`
quoting the printed scorecard; the full gate; strict Clippy on latest
stable. No live daemon run: the benchmark is the end-to-end run.

## Risks and rollback

- Scripted models make the numbers a regression signal, not a quality
  measure; the docs say so.
- The simulated `TypeCheck` stands in for cargo; its message format
  mirrors cargo's `--> path:line:col`.
- Revert the branch.

## Approvals needed

One new test file; no dependency, deletion, rename, persisted schema, or
migration guide (B would add a workspace member).

## Progress log

- 2026-10-28 — drafted after #81 (AO7a merged). Next: agreement and the
  location decision.
- 2026-10-28 — agreed ("A": a test module). Exploring the scripted worker
  found `task.retry_feedback` is written by the runtime and read by no
  worker, so a retry never knew why it failed; the user chose to fix it in
  this slice ("A"): `worker/context.rs` adds each entry as untrusted data
  after the instruction (1 test). Corrections to the scenarios: a single
  high-risk target is Single (the one-target rule comes first), so
  scenarios 3–6 expect `single`; the default budget allows 3 retries; the
  simulated `TypeCheck` replaces the baseline's skipped entry. Two harness
  bugs fixed while running it (the scripted reviewer read the wrong
  section; the scripted worker did not unwrap the untrusted-data
  envelope). Verified: the benchmark passes all seven rows (scorecard in
  the PR); with the worker fix disabled, scenario 4 fails (3 retries, not
  merged), so the benchmark catches the bug; worker tests 46; workspace
  tests all pass; full gate (10 steps, strict Clippy on Rust 1.99.1, latest stable).
