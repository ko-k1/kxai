# AO2f: the policy gateway's tokens count against the task's budget

Status: complete — 2026-10-28

## Goal

A task's token budget bounds everything the system spends on it. Today
the LLM policy gateway — asked when the rules cannot settle which targets
change together — spends tokens outside it: the worker or coordinator
still gets the full `max_tokens`, and the delegation report's `Usage:`
line leaves the gateway call out. After this slice the gateway's tokens
are charged to the task before its agent is built, and the report counts
them.

## Today (checked in code)

- `ApplicationBehaviorFactory::execution_plan` (`agent/factory.rs`) asks
  the gateway (`policy_gateway::ask`) at most once, when the task's
  behavior is built; `ask` drops `Response::token_usage` and returns only
  the parsed answer (a malformed answer's tokens are lost too).
- The worker bounds its loop by `task.budget.max_tokens`
  (`worker/context.rs`, `with_max_total_tokens`); the coordinator splits
  it among steps (`execution_plan::split_tokens`). Both get the stored
  task's full budget.
- The report's `Usage:` sums `token_usage` of the task's journaled agent
  events; the plan line says `gateway …: answered …` without tokens
  (`PlanRecord.gateway`).

## Scope

- In: `policy_gateway::ask` returns the tokens it spent with its result
  (answered or malformed); `GatewayOutcome` carries them; the factory
  builds the worker or coordinator from a copy of the task whose
  `max_tokens` is reduced by them; `PlanRecord.gateway_tokens`; the plan
  line names them and the `Usage:` total includes them; tests; docs.
- Out: charging the independent review's tokens (it runs after the
  worker, in validation — a later slice), a timeout's tokens (the provider
  reports none), changing the stored task's budget, cost in money.

## Decision: what the agent gets after the gateway

- **A (recommended): the remainder.** `max_tokens - gateway tokens`
  (saturating). A remainder of zero is not built: the task fails with
  "the policy gateway spent the task's token budget" (the default budget
  is 200 000 and one gateway call is a few thousand, so this guards only a
  tiny explicit budget).
- **B: report only.** The agent keeps the full budget; the report and log
  name the gateway's tokens. Visible, but the budget still does not bound
  the task.

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/agent/policy_gateway.rs` | `ask` returns `Asked { result, tokens }`; tests |
| `crates/application/src/agent/factory.rs` | `GatewayOutcome` with tokens; the behavior is built from the charged task; zero remainder refused; log field `gateway_tokens`; tests |
| `crates/application/src/agent/plan_log.rs` | `PlanRecord.gateway_tokens` (in-memory only, not persisted) |
| `crates/application/src/daemon/chat/coding_task/report.rs` | plan line `gateway (…, N tokens)`; `Usage:` includes them; test |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | scenarios that ask the gateway (2, 7) assert the report's usage counts its tokens |
| docs | `docs/core/adaptive-orchestration.md`, `dev/gaps.md` (AO2), `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

(A) A task whose plan asked the gateway runs on its budget minus the
gateway's tokens; the report's usage grows by them. No wire, persisted,
config, or CLI change (`PlanRecord` is an in-memory log); no migration
guide.

## Tests

- gateway: an answered and a malformed answer both report the provider's
  `token_usage`.
- factory: a task that asked the gateway builds its worker with
  `max_tokens` reduced by the gateway's tokens, and a coordinator splits
  the reduced budget; a budget the gateway used up is refused with the
  message; a task that did not ask keeps its budget.
- report: the plan line names the gateway tokens and `Usage:` adds them.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable.

## Risks and rollback

- A tiny explicit budget can now fail before any work: intended, and the
  message says why. Revert the branch.

## Approvals needed

None: no new file outside this plan, dependency, deletion, rename,
persisted schema, or migration guide.

## Progress log

- 2026-10-28 — drafted after #89 (AO6d merged). Next: agreement and the
  A/B decision.
- 2026-10-28 — agreed ("A"). Built on `feat/gateway-tokens`. `ask` returns
  `Asked { result, tokens }`; a provider error or timeout spends 0. The
  factory charges a copy of the task (`charged`) after recording the plan,
  so the coordinator splits the reduced budget too; a budget the gateway
  used up is `GatewaySpentBudget`. The benchmark reads `(N by the policy
  gateway)` from each report and asserts 10 per gateway call (scenarios 2
  and 7). Verified: `agent::` 39 (3 new: tokens of an answered and a
  malformed answer; `charged`; an exhausted budget is not built and the
  plan records the tokens); application 235; the benchmark's ten rows;
  full gate (10 steps, strict Clippy on rustc 1.99.1, latest stable).
