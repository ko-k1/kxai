# AO2: rule-based policy engine and coupling-aware routing

Status: complete — 2026-10-28

## Goal

Replace the file-count routing rule ("more than one writable path makes a
coordinator") with a pure, rule-based `decide(task, coupling) ->
ModeDecision` that picks Single, Small Multi-Agent, or Full Orchestrated, the
shape that runs it today, its reasons, and what it could not settle.

## Scope

- In: policy types and rules, a code-graph coupling check between targets,
  routing in the factory, the worker accepting several writable targets,
  tests, docs.
- Out: the LLM gateway (unresolved questions are recorded for it; AO2b),
  showing the decision in the report/protocol/clients, storing it on `Task`,
  execution plans (AO3).

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/task_policy.rs` (new), `lib.rs` | `ExecutionMode`, `ExecutionShape`, `Coupling`, `PolicyReason`, `Unresolved`, `ModeDecision`; pure `decide` |
| `crates/application/src/code_graph/coupling.rs` (new), `mod.rs`, `projection.rs` | `CodeGraphService::target_coupling`: confident caller edges between definitions in target `.rs` files; `Unknown` unless every target was analyzed on a fresh index; `refresh_within`/`Freshness` widened to `pub(super)` |
| `crates/application/src/agent/factory.rs` | routes on `decide`, logs `execution mode decided` |
| `crates/agents/src/worker/context.rs`, `worker/tests.rs` | drop the one-writable-target guard and `CodeWorkerBuildError::MultipleWritableTargets` (agreed mid-task: the worker's change tracker already handles many files) |
| docs | adaptive orchestration, worker agent, workflow, gaps, roadmap, tasks, changelog |

## Rules (first match wins)

1. At most one distinct writable target → Single, worker.
2. Coupled targets → Single, worker.
3. High risk → Full Orchestrated, coordinator until AO3/AO7.
4. Otherwise → Small Multi-Agent, coordinator; unknown coupling recorded as
   unresolved.

## Behavior and compatibility

Only rule 2 changes what runs. No wire, persisted, or config change; a
workspace-internal public error variant is removed.

## Tests

Core: one per rule plus rule order. Coupling: coupled, independent (with a
name-only method call), unknown for non-Rust/directory/unindexed targets,
coupling found despite an unindexed target, unavailable index. Factory:
coupled targets build a worker without a runtime; independent ones need the
coordinator's runtime. Worker: two writable targets both proposed, a third
write outside scope refused.

## Verification

Focused tests, full gate, strict Clippy on latest stable, a live scratch
daemon with a coupled and an uncoupled two-file task.

## Risks and rollback

Name-matched edges can over-report coupling; the cost is one worker instead
of a split, the safer direction. Type-only dependencies are missed. A
multi-target build now refreshes the graph once for coupling, before the
worker's code map refreshes it again: on a cold index the runtime's dispatch
can wait up to twice `REFRESH_WAIT` (1 s each). Revert the branch.

## Progress log

- 2026-10-28 — drafted; agreed ("go ahead") with the rule-2 behavior change
  and the gateway deferred. Built on `feat/policy-engine`. The worker's
  one-writable-target guard was not in the draft; relaxing it was agreed
  ("Relax the guard").
- 2026-10-28 — built. Verified: 6 policy, 5 coupling, 1 factory routing,
  and 1 worker multi-target test (replacing the refusal test); `koteli-agents`
  worker suite (45) and factory suite (8) green; full gate (10 steps);
  strict Clippy on Rust 1.99.1 (latest stable). Live, scratch HOME daemon on
  a stub OpenAI-compatible model, project `src/{lib,parser,util}.rs` where
  `lib.rs` calls `parser::parse`: `[lib.rs, parser.rs]` logged `mode="single"
  runs_as="worker" reasons=coupled targets: src/lib.rs calls into
  src/parser.rs`, one worker wrote both files and the task merged;
  `[parser.rs, util.rs]` logged `small-multi-agent`/`coordinator`, its two
  children `single`/`worker` (`one writable target`), all merged;
  `[docs/a.md, docs/b.md]` logged `unresolved=coupling of the targets is
  unknown`. Not covered: the LLM gateway (AO2b), type-only coupling,
  non-Rust coupling, the decision outside the daemon log. Next: AO2b or AO3.
