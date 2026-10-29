# A parent's spent tokens come out of its sub-agents' share (Roadmap 4.1 follow-up)

Status: complete — 2026-10-29

## Goal

Make a task's token budget bound a parent and its sub-agents together
(AO3b): a sub-agent gets only what the parent has not spent, and the parent
may not spend what it gave away.

## Today (checked in code on master c2248da)

- `spawn_subtask` gave each child half of the budget earlier children left,
  ignoring the parent's own spend.
- The parent's tool loop kept its whole `max_tokens` limit after giving
  tokens away, so a 100k task could spend about 100k in the parent and
  nearly as much again in its children.

## Scope

- In: a meter shared by an attempt's tool loop and its `spawn_subtask`; the
  child's share from what is left after spend and earlier shares; the
  loop's limit lowered by the shares; tests; docs.
- Out: returning a finished child's unused tokens (children do not report
  their spend to the parent's tool).

## Changes

| File | Change |
|---|---|
| `crates/core/src/tool_loop.rs` | `TokenMeter` (`spent`, `reserved`, `reserve`, `release`, `record_spent`); `ToolLoopConfig::with_meter`; the limit counts the reserve |
| `crates/agents/src/worker/context.rs` | `CodeWorkerInput::with_meter` into the loop config |
| `crates/agents/src/worker/spawn.rs` | `SpawnSubtask` reserves from the meter instead of its own counter |
| `crates/application/src/agent/factory.rs` | one meter per worker, shared with its `spawn_subtask` |
| docs | adaptive orchestration (sub-agents), gaps, tasks (T-077), changelog |

## Behavior and compatibility

A spawning parent's children get smaller shares once it has spent tokens,
and its loop stops earlier by what it gave away. A worker that never spawns
reserves nothing and behaves as before. No wire, config, or persisted
change.

## Decisions

1. Every worker gets a meter, not only spawning ones: with nothing
   reserved it changes nothing, and the factory stays one path.
2. `TokenMeter::reserve` takes the share rule as a closure, so the half and
   the 16 000 floor stay in `spawn_subtask` while reading and reserving stay
   one locked step.

## Progress log

- 2026-10-29 — drafted after #98; agreed ("go ahead"). Built on
  `feat/parent-spend-budget`. Verified: tool-loop tests that a reserve lowers
  the loop's limit and the loop records its spend, and that a meter reserves
  only from what spend and earlier reserves left; a `spawn_subtask` test where
  after 60 000 of 100 000 spent a child gets 20 000 and, after 70 000 spent,
  the next spawn is refused naming both; a worker test where 50 spent and 40
  given fit a budget of 100 and 60 given fails with `BudgetExceeded { limit:
  100, actual: 110 }`; mutation checks (dropping the spend from `reserve`
  fails the spawn test, dropping the reserve from the loop's limit fails the
  worker test); full gate (10 steps) on Rust 1.99.1. No live run: the change
  is inside the worker's loop and tool, which the tests drive through the
  real worker and tool types, and the stub model reports a fixed 15 tokens
  per call, too few to reach a share.
