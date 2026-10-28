# AO2g: the independent review's tokens count against the task's budget

Status: complete — 2026-10-28

## Goal

AO2f charged the policy gateway's tokens to the task's budget, and the
report counts them. The independent review (AO7a) still calls a model for
free: its tokens appear in no budget, no report, and no benchmark row.
`dev/gaps.md` (AO2) lists "the review's tokens in the budget" as missing.
After this slice:

- each review's tokens are recorded per task;
- the delegation report counts them;
- a retry after a review starts with them taken from its budget.

## Today (checked in code)

- `agent/reviewer.rs` `ReviewingPipeline::ask` calls
  `model.think(conversation)` and keeps only `response.content`;
  `response.token_usage` is dropped. The pipeline has no bus or log.
- The token budget is per attempt: `task.budget.max_tokens` caps one
  worker's tool loop (`worker/context.rs`). Every attempt, retries
  included, is built by
  `ApplicationBehaviorFactory::create_application_behavior`. That method
  asks the gateway and calls `charged(task, gateway.tokens())`.
- A review that rejects the change is a soft `Review` failure. The runtime
  retries the task with the finding as feedback (`runtime/outcome.rs`).
- The report's Usage line sums the journaled `AIThinkCompleted` tokens and
  `PlanRecord.gateway_tokens` (`report.rs`). The reviewer has no agent, so
  nothing is journaled for it.
- `PlanLog` (in-process, bounded, taken by the delegation) is the
  precedent for system spend the journal does not carry.

## Scope

In:

- A bounded in-process `ReviewSpend` log: task id → tokens summed over
  that task's reviews.
- `ReviewingPipeline` records the provider's tokens after every review
  that got an answer, including one that failed to parse.
- When the factory builds an attempt, it reads the log and charges the
  gateway's tokens plus the recorded review tokens. If that leaves no
  budget, the build is refused, as it already is for the gateway alone.
- The delegation report adds the task's and its sub-tasks' review tokens
  to the Usage total, followed by `(N by the reviewer)`.
- The benchmark records `review_tokens`.
- Tests and docs.

Out:

- Refusing the review's own call when the budget is short. The review runs
  after the attempt, and its answer is capped at 1 024 tokens.
- A journaled event. It would be a wire change, which is the same reason
  `PlanLog` stays in process.
- Cost in money.

## Decision: does the review's spend shrink the retry?

- **A (recommended): count and charge.** The report counts the tokens, and
  the attempt after a review starts with them taken from its budget, as
  the gateway's tokens are. A task whose reviews used up the budget is
  refused with a clear error instead of retrying for free.
- **B: count only.** The report and benchmark show the spend; retries keep
  the full budget. This is smaller, but the gap's "in the budget" stays
  open.

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/agent/reviewer.rs` | keep `response.token_usage` and record it in `ReviewSpend`; the `ReviewSpend` type, bounded like `PlanLog` |
| `crates/application/src/agent/factory.rs` | own a `ReviewSpend` and expose it; charge the gateway's tokens plus the recorded review tokens; the budget error's message names both |
| `crates/application/src/agent/mod.rs` | export `ReviewSpend` |
| `crates/application/src/daemon/bootstrap.rs` | give the review pipeline and the delegation pipeline the factory's `ReviewSpend` |
| `crates/application/src/daemon/chat/coding_task.rs`, `coding_task/report.rs` | take the task's and its children's review tokens; add them to the Usage total and name them |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | wire the log; add a `review_tokens` row; assert the reviewed scenarios report their scripted tokens |
| docs | `docs/core/adaptive-orchestration.md`, `dev/gaps.md` (AO2, AO7), `dev/tasks.md`, `CHANGELOG.md` |

## Behavior and compatibility

- The delegation report's Usage line counts more tokens and may add
  `(N by the reviewer)`.
- With A, a retry after a review gets a smaller per-attempt budget.
- No wire, persisted-format, config, or CLI-option change, so no
  migration guide.

## Tests

- Reviewer: an answered review and a malformed answer both record the
  provider's tokens; a review skipped before asking records none.
- Factory (A): an attempt after a 1 500-token review starts with its
  budget reduced by 1 500, plus the gateway's tokens; a review spend at
  or above the budget refuses the build.
- Report: the Usage line adds the reviewer's tokens and names them.
- Benchmark: the reviewed scenarios show nonzero `review_tokens`, and the
  totals still match.

## Verification

- Focused tests in `koteli-application`: reviewer, factory, report, and
  `orchestration_benchmark -- --nocapture`.
- The full gate.
- Strict Clippy on latest stable.

## Risks and rollback

- With A, a retry after an expensive review may run out of budget sooner.
  That is the intended accounting. Reverting the branch undoes it.

## Approvals needed

None: no new file outside this plan, no new dependency, deletion, rename,
persisted schema, or migration guide.

## Progress log

- 2026-10-28 — drafted after #92 (AO5f merged). Next: agreement and the
  A/B decision.
- 2026-10-28 — agreed ("A"). Built on `feat/review-tokens-budget`.
  `ReviewSpend` lives in `reviewer.rs`; the factory owns it and hands it
  to the pipeline at `install(models, spend)` and to the delegation with
  `with_reviews`. The budget error became `SpentBudget { gateway, review,
  budget }` ("the policy gateway and earlier reviews spent the task's
  token budget (G + R of B tokens)"), so the AO2f message changed. The
  benchmark's parser reads `N by <spender>` for both spenders. Verified:
  reviewer 3 new tests, factory 2 new tests, `koteli-application` focused
  run 74 passed; benchmark passes with `(10 by the reviewer)` per review
  (40 for the defect on every attempt); full gate 10 steps (rustc 1.99.1).
