# AO3: execution plans grouped by coupling

Status: complete — 2026-10-28

## Goal

Turn the mode decision into an execution plan whose steps are groups of
targets that must change together, so a coordinator runs the fewest children
that keep every call between targets inside one worker.

## Scope

- In: coupling as every call edge between targets, a pure plan compiler, the
  coordinator running plan steps, factory wiring, the delegation report
  naming every target of a child (agreed mid-task), tests, docs.
- Out: the LLM gateway (AO2b), roles other than implementer, per-step
  permissions (AO4), budget splitting, the plan outside the daemon log.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/task_policy.rs` | `Coupling { edges: Vec<CallEdge>, complete }`; `target_groups` (union-find, path order); rule 2 is "all targets form one group" |
| `crates/core/src/execution_plan.rs` (new), `lib.rs` | `ExecutionPlan { decision, steps }`, `PlanStep { writes }`, `compile` |
| `crates/application/src/code_graph/coupling.rs` | collects every confident edge |
| `crates/application/src/agent/factory.rs` | compiles and logs the plan (`execution plan compiled`); passes it to the coordinator |
| `crates/agents/src/coordinator.rs` | one child per step; `TooFewSteps`, `StepTargetNotWritable`, `TargetNotCoveredOnce` replace `InsufficientWritableTargets` |
| `crates/application/src/daemon/chat/coding_task.rs`, `coding_task/report.rs`, `coding_task/tests.rs` | `ChildReading.targets`; report lines and agent reports name all of a child's targets |
| docs | adaptive orchestration, worker agent, workflow, gaps, roadmap, tasks, changelog |

## Behavior and compatibility

A partly coupled multi-target task splits into its groups (AO2 ran it on one
worker). Fully coupled tasks still run on one worker, fully independent ones
one child per file. The daemon log line is renamed. No wire, persisted, or
config change; workspace-internal constructor and error variants change.

## Tests

Policy: rules on the new coupling, chains and path order, Windows separators
and foreign edges. Plan: single, chain, mixed groups, unknown coupling.
Coupling: all edges, none, incomplete, edges beside an unindexed target,
unavailable index. Coordinator: a step with two targets becomes one child; a
plan with one step, a foreign target, a duplicate, or a missing target is
refused. Factory: a mixed task's plan has two steps and needs the runtime.
Report: a grouped child is named by both targets.

## Verification

Focused tests, full gate, strict Clippy on latest stable, a live check with
the live-check-delegation skill on `[lib.rs, parser.rs, util.rs]`.

## Risks and rollback

Grouping inherits the name-matching limits of the coupling check; it can
over-group, which costs parallelism, the safe direction. Revert the branch.

## Progress log

- 2026-10-28 — drafted after #72; agreed ("ok"). Built on
  `feat/execution-plans`. Naming every target of a child in the report was
  not in the draft; agreed ("Fix it here").
- 2026-10-28 — built. Verified: policy 8, plan 3, coupling 5, coordinator 12
  (2 new), factory 8, and the extended report test; `koteli-application` lib
  200 passed; full gate (10 steps) on Rust 1.99.1 (latest stable). Live, with
  the live-check-delegation skill on `[src/lib.rs, src/parser.rs,
  src/util.rs]` where `lib.rs` calls `parser::parse`: the parent logged
  `mode="small-multi-agent" runs_as="coordinator" steps=src/lib.rs,
  src/parser.rs; src/util.rs reasons=2 separable groups`; the grouped child
  logged `single`/`worker` (`all targets are coupled`) and its worker wrote
  both files; all three tasks merged. Not covered: roles, per-step
  permissions and budgets, the plan outside the daemon log, the LLM gateway.
  Next: AO2b or AO4.
