# AO2b: the policy's LLM gateway

Status: complete — 2026-10-28

## Goal

When the rules cannot settle a decision — today only unknown coupling, such
as `.md` or unindexed targets — ask a model one structured question (which
targets must change together) and feed its answer to the policy, never let
it decide by itself.

## Scope

- In: a typed gateway answer and its use in the policy, a "coordinator
  child runs its step on one worker" rule, the gateway call in the
  application layer, factory wiring and logging, tests, docs.
- Out: gateway tokens counted against the task budget, other unresolved
  questions, the decision outside the daemon log, AO4.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/task_policy.rs` | `GatewayAnswer`, `Uncertainty`; `decide_with_answer`: an accepted answer (not high uncertainty, coupling incomplete) adds edges between the task's own targets, clears `CouplingUnknown`, adds `GatewayGrouped`; a task with a `parent` runs on one worker (`ParentPlanStep`) so a second, different answer cannot re-split a merged group |
| `crates/core/src/execution_plan.rs` | `compile_with_answer` |
| `crates/application/src/agent/policy_gateway.rs` (new), `agent/mod.rs` | builds the question (paths, description, criteria as untrusted data; 2 KiB excerpts only with a read grant), one call on the task's profile backend, 20 s timeout, 1024 tokens, 2–12 targets, parses JSON |
| `crates/application/src/agent/factory.rs` | asks only when the decision is unresolved and the task is no child; logs the gateway outcome |
| docs | adaptive orchestration, gaps, roadmap, tasks, changelog |

## Behavior and compatibility

Tasks with unknown coupling make one extra model call; with the offline mock
the answer does not parse and routing is as before. Children already ran as
single. No wire, persisted, or config change.

## Tests

Policy: an answer merges groups, a high-uncertainty answer is ignored,
foreign paths are ignored, a child runs single. Gateway: a valid answer
parses, bad JSON and unknown uncertainty are refused, excerpts only with a
read grant, provider errors stay unresolved. Factory: two `.md` targets that
a fake backend groups run as one step on a worker.

## Verification

Focused tests, full gate, strict Clippy on latest stable, a live check with
the stub model answering the gateway for `[docs/a.md, docs/b.md]`.

## Risks and rollback

A misleading or injected answer can only merge the task's own targets onto
one worker with the same grants. Revert the branch.

## Progress log

- 2026-10-28 — drafted after #73; agreed ("yes"). Built on
  `feat/policy-gateway`.
- 2026-10-28 — built. Verified: policy 11 (3 new), plan 4 (1 new), gateway
  4, factory 9 (1 new); `koteli-application` lib 205, `koteli-core` lib 80,
  `koteli-agents` 77 passed; full gate (10 steps) and strict Clippy on Rust
  1.99.1 (latest stable). Live, with live-check-delegation and a copy of its
  stub that answers the gateway and edits `.md`, on `[docs/a.md, docs/b.md,
  docs/c.md]`: the parent logged `mode="small-multi-agent"
  runs_as="coordinator" steps=docs/a.md, docs/b.md; docs/c.md reasons=2
  separable groups; the LLM gateway grouped the targets unresolved=
  gateway=answered (low uncertainty, recommends single): b.md quotes a.md`;
  both children logged `a step of its parent's plan` and `gateway=not
  asked`; the grouped worker wrote both files; all three tasks merged.
  Proposed P10 (the stub answers the gateway). Not covered: gateway tokens in
  the budget, other unresolved questions. Next: AO4.
