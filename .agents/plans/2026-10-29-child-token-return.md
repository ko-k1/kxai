# A finished sub-task gives its unused tokens back to its parent (Roadmap 4.1 follow-up)

Status: complete — 2026-10-29

## Goal

Make a sub-task's share of its parent's budget (AO3b) a reservation, not a
spend: once the child ends, what it did not use is the parent's again, for
its own work and for later sub-tasks.

## Today (checked in code on master a266a9b)

- `spawn_subtask` reserves the child's share on the parent's `TokenMeter`
  and never releases it after the child ends, so a parent that hands off a
  few small files runs out of budget early.
- No component reports a child's spend: the runtime counts no tokens per
  task, and each attempt's meter is held only by the factory.

## Scope

- In: `TokenMeter::used`; a factory-owned, bounded record of each task's
  attempts' meters and gateway tokens, read with its review tokens; the
  tool releasing `share - used` when the child ends and saying so; tests;
  docs.
- Out: charging a parent for a child whose retries used more than its
  share (each attempt gets a fresh budget, a separate gap); a child that ran
  as a coordinator returning tokens.

## Changes

| File | Change |
|---|---|
| `crates/core/src/tool_loop.rs` | `TokenMeter::used` (`spent + reserved`) |
| `crates/agents/src/worker/spawn.rs` | `ChildSpend` trait; `SpawnSubtask` releases what an ended child left and reports it |
| `crates/application/src/agent/spend.rs` (new), `factory.rs`, `mod.rs` | `TaskSpend`: each attempt's meter and gateway tokens per task, plus its review tokens |
| docs | adaptive orchestration (sub-agents), gaps, tasks (T-078), changelog |

## Behavior and compatibility

After a child ends, its parent's loop limit and next share grow by what the
child left. A worker that never spawns behaves as before. No wire, config,
or persisted change.

## Decisions

1. Unknown means used: a child with no recorded attempt (a coordinator, an
   evicted record) or one whose state cannot be read returns nothing.
2. A child that used more than its share returns nothing, and its parent is
   not charged the excess.
3. A child's `reserved` already counts its own children, since they give
   back what they leave; so `used` is correct at every depth without
   walking descendants.

## Progress log

- 2026-10-29 — drafted after #99; agreed ("go ahead"). Built on
  `feat/child-token-return`. Verified: a meter test that `used` is spend
  plus what children still hold; a `spawn_subtask` test where a child given
  50 000 that used 10 000 gives 40 000 back, the result says so, and the
  next child gets 45 000; one where a child with no recorded spend, or with
  70 000 used of 50 000, gives nothing back; `TaskSpend` tests that a task
  used every attempt with its gateway and review tokens, that a review
  alone is no attempt, and the bound; a factory test that a refused build
  records nothing and two built attempts count their gateway tokens;
  mutation checks (dropping the give-back fails the spawn test, dropping
  the reserve from `used` fails the `TaskSpend` test); full gate on Rust
  1.99.1. No live run: the stub model's 15 tokens per call reach no share,
  and the tests drive the real tool, meter, and factory.
