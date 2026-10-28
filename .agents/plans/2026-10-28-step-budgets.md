# AO3b: a split task's sub-tasks share its token budget

Status: complete — 2026-10-28

## Goal

A delegation's token budget bounds the whole delegation, however the
system splits it. Today every sub-task inherits the parent's full budget,
so a task granted 200 000 tokens and split into three steps may spend
600 000, and a re-plan's joined sub-task gets another full budget on top.
The plan's steps should divide the parent's budget instead.

## Today (checked in code)

- `run_coding_task` grants each delegation `TASK_MAX_TOKENS = 200_000`
  (`daemon/chat/coding_task.rs:56`).
- `child_for` in `crates/agents/src/coordinator.rs` copies `task.budget`
  into each child; the coordinator test
  `decomposition_preserves_shared_context_budget_profile_and_permissions`
  asserts the child's `max_tokens` equals the parent's.
- A worker enforces `budget.max_tokens` as its own total
  (`worker/context.rs`: `with_max_total_tokens`) and as each request's
  output cap (`SamplingWorkerBackend::new(…, max_tokens)`).
- AO6c's joined sub-task is built by the same `child_for`.

## Scope

- In: `koteli_core::execution_plan::split_tokens(total, weights, floor)`
  (pure); the coordinator gives each step its share and a joined step the
  sum of the shares of the steps it replaces (never more than the
  parent's); the coordinator logs each child's budget; the report's
  sub-task lines are unchanged; tests; docs.
- Out: duration and retry budgets (children run in parallel inside the
  parent's deadline, which still bounds them), measuring actual spend and
  re-allocating unspent tokens, budgets for the gateway or reviewer calls.

## Rules (deterministic)

- Each step's share is `total × (its targets / all targets)`, rounded
  down, but at least `min(total, 16 000)` so a one-file step can still
  answer; the remainder from rounding goes to the first step.
- The floor can make the shares exceed `total` only when there are more
  than `total / 16 000` steps (13 for 200 000); then every step gets
  `total / steps`.
- A joined step gets the sum of its replaced steps' shares.

## Decision: how the budget is divided

- **A (recommended): by targets.** A step writing three files gets three
  times a one-file step's tokens — closest to the work each does.
- **B: equally.** Simpler to predict, but a large group starves while a
  one-file step idles.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/execution_plan.rs` | `split_tokens` per the rules, with tests |
| `crates/agents/src/coordinator.rs` | `child_for` takes the step's budget; `decompose` assigns shares; the re-plan gives the joined step the replaced shares; log `budget` on submission; tests (the existing assertion now checks the share) |
| docs | `docs/core/adaptive-orchestration.md` (AO3 bullet), `docs/agents/worker-agent.md` (coordinator section), `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

A split delegation spends at most its budget (plus, after a re-plan, the
replaced shares again); each sub-task's per-request output cap shrinks
with its share, never below 16 000 tokens. No wire, persisted, config, or
CLI change; no migration guide.

## Tests

- core: shares sum to the total and follow the weights; the floor;
  rounding remainder; the many-steps fallback; one step gets everything.
- agents: three steps of 2, 1, 1 targets get 100 000 / 50 000 / 50 000 of
  200 000; a joined step gets its replaced steps' sum.
- benchmark: its nine rows still pass.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable.

## Risks and rollback

- A large step that needed more than its share fails on budget where it
  succeeded before; the failure says so, and the delegation's total is
  now what the chat was promised. Revert the branch.

## Approvals needed

None: no new file, dependency, deletion, rename, persisted schema, or
migration guide.

## Progress log

- 2026-10-28 — drafted after #86 (AO2e merged). Next: agreement and the
  division decision.
- 2026-10-28 — agreed ("go ahead A": by targets). Built on
  `feat/step-budgets`. The coordinator needed no new field: each step's
  share is read back from its sub-task. The floor is applied by raising
  the small steps and re-dividing what is left among the others, repeated
  until none falls below it. The existing decomposition test now checks
  that the children's tokens sum to the parent's (its 4 000-token default
  splits 2 000 / 2 000) instead of each equalling it. Verified:
  `execution_plan` 6 (2 new); `coordinator` 16 (1 new: 50 000 / 50 000 /
  100 000 of 200 000, and a joined step taking 100 000); the benchmark's
  nine rows pass; workspace tests all pass; full gate (10 steps, strict
  Clippy on Rust 1.99.1, latest stable).
