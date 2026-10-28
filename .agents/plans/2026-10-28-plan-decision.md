# AO2c: the delegation report states the plan the system chose

Status: complete — 2026-10-28

## Goal

The delegating chat sees how the system decided to run its task — mode,
shape, steps, the rules that decided, unresolved questions, and what the
LLM gateway said — instead of that living only in the daemon log. The
benchmark then measures the mode the policy actually chose rather than
inferring it from the shape the runtime ran.

## Today (checked in code)

- `ApplicationBehaviorFactory::create_application_behavior` compiles an
  `ExecutionPlan` (`ModeDecision { mode, runs_as, reasons, unresolved }`
  and its steps) and a `GatewayOutcome` per task, logs `execution plan
  compiled`, and keeps nothing.
- `dev/gaps.md` AO2: "Missing: … showing the decision outside the daemon
  log". AO5a left decision deltas out because a new `Event` variant is a
  wire change (older clients fail the frame decode).
- The factory and the delegation pipeline are both in `koteli-application`;
  bootstrap builds the factory before the pipeline.
- The AO8a benchmark infers the mode from the runtime's shape (children or
  not, and risk).

## Scope

- In: a bounded in-process `PlanLog` the factory writes per task (latest
  attempt wins); the pipeline takes the root's and its children's records
  when the delegation settles; the report's `Plan (by the system):` line;
  the benchmark reads the mode from it; tests; docs.
- Out: a journaled event or anything on the wire, showing plans in
  TUI/GUI/CLI, persisting plans, plans for tasks no chat delegated (a
  `task retry` still only logs).

## Decision: where the decision is kept

- **A (recommended): in process.** A `PlanLog` shared by the factory and
  the pipeline, like AO5b's checks. No wire change; only the delegating
  chat sees it.
- **B: a journaled `PlanCompiled` event.** Clients could show it, but it
  is a wire change: older clients fail to decode an unknown variant, so it
  needs a compatibility plan first (rule `compatibility`).

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/agent/plan_log.rs` (new), `agent/mod.rs` | `PlanRecord { mode, runs_as, steps, reasons, unresolved, gateway }` as display strings; `PlanLog` (bounded to 1 024 tasks, oldest dropped) with `record` and `take` |
| `crates/application/src/agent/factory.rs` | record each compiled plan beside the log line; `plans()` accessor |
| `crates/application/src/daemon/chat/coding_task.rs`, `report.rs`, `tests.rs` | `with_plans`; take the root's and children's records on settle; `Plan (by the system): small-multi-agent (coordinator), 2 steps: [src/x.rs] [src/y.rs]; because: …; gateway: …` after the risk line, the gateway's rationale marked as model output and truncated |
| `crates/application/src/daemon/bootstrap.rs` | pass the factory's log to the pipeline |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | mode read from the report's plan line |
| docs | `docs/core/adaptive-orchestration.md`, `docs/agents/conversational-agent.md`, `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

The tool result gains one line. No wire, persisted, config, or CLI change;
no migration guide. Memory: at most 1 024 small records.

## Tests

- application: the log keeps the latest attempt, drops the oldest past its
  bound, and `take` removes; a delegated two-target task's report names
  its mode, steps, and the gateway; a single-target task's report says
  single with its rule; the benchmark's mode column comes from the plan.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable.

## Risks and rollback

- The gateway's rationale is model output in the chat's context; it is
  labelled and cut to 200 characters. Revert the branch.

## Approvals needed

One new file; no dependency, deletion, rename, persisted schema, or
migration guide.

## Progress log

- 2026-10-28 — drafted after #83 (AO7b merged). Next: agreement and the
  storage decision.
- 2026-10-28 — agreed ("go ahead A": in process). Built on
  `feat/plan-decision`. The plan rides on `TaskStory` (as `follow` does)
  instead of a new `render` argument. `take` also drops the id from the
  bound's order, so a log whose plans are always taken stays empty. The
  benchmark's mode now comes from the report's plan line (scenario 2 reads
  `small-multi-agent (coordinator) … because: 2 separable groups, the LLM
  gateway grouped the targets`), so a wrong policy decision would fail it
  even when the runtime's shape looked right. Verified: `plan_log` 2; the
  benchmark's seven rows pass with every report carrying its plan line;
  workspace tests all pass; full gate (10 steps, strict Clippy on Rust
  1.99.1, latest stable).
