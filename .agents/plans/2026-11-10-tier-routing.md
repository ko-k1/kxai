# Model tiers S2: a task runs on the model of its complexity tier

Status: complete — 2026-11-10

Initiative I-002 Slice S2 ([now](../../dev/now.md)), task T-082. Builds on S1
([task complexity score](2026-11-10-task-complexity-score.md)).

## Goal

When `agents.toml` declares `fast`, `balanced`, or `powerful`, a delegated
task whose plan's complexity selects that tier runs its calls on that
profile's provider and model. A declared risk profile for the task's risk
wins over the tier (approved boundary). Without tier profiles nothing
changes.

## Scope

- In: `model_profile`'s starting profile; the `task model routed` log; the
  seeded `agents.toml` template; docs.
- Out: `Specialized` tiers, escalation driven by confidence or spend,
  routing the first attempt's coupling question by tier (it runs before
  the plan is scored).

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/agent/factory.rs` | `tier(task)` reads the latest plan's complexity from the plan log; `model_profile` starts at the risk profile, else the tier profile, else the task's own; the log names the tier; routing test. |
| `crates/infrastructure/src/agent_profiles.rs` | Seeded template comments a `fast` example. |
| `docs/architecture/configuration.md`, `docs/operations/model-router.md`, `CHANGELOG.md` | Tier profiles as Current. |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | Slice, task, and gap state. |

## Behavior and compatibility

- Config: `fast`, `balanced`, and `powerful` become profile names with a
  system role, like the risk profiles. An existing profile with one of
  these names now also routes tasks of its tier; the CHANGELOG says so.
- No wire, persisted, or public API change.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A fast-scored task runs on `fast`, a powerful-scored one on `powerful`, a balanced one with no `balanced` profile on its own; before any plan, its own | factory unit | model names |
| A declared `high-risk` profile wins over `powerful`; with no `low-risk` profile the tier still routes a low-risk task | factory unit | model names |

## Verification

Focused tests; mutants (tier lookup removed, tier before risk); full gate;
live: scratch daemon with `fast` and `powerful` profiles on stub models
with distinct names, a simple and a heavy delegation, and the `task model
routed` log plus each task's usage naming the model.

## Risks and rollback

A user's existing `fast` profile starts routing tasks; documented. Revert
the commit to back out.

## Approvals needed

None beyond I-002's approval and its approved risk-first boundary.

## Progress log

- 2026-11-10 — drafted and implemented under I-002's approval. Focused
  tests green; mutants killed: dropping the tier lookup, and checking the
  tier before the risk profile.
- 2026-11-10 — live, stub model, scratch daemon with `fast` (`stub-fast`)
  and `powerful` (`stub-powerful`) profiles: `TARGETS: src/w.rs` → `0.08
  fast`, `task model routed … tier="fast" profile="fast" model=stub-fast`,
  `task status` attempt `stub-fast 2 calls`. Eight targets in eight areas
  with `build.rs` naming the rest → `0.65 powerful: files 8 (+0.25), coupling
  7 (+0.15), persisted or build 1 (+0.10), areas 8 (+0.10), new work 1
  (+0.05)`, routed `profile="powerful" model=stub-powerful`, attempt
  `stub-powerful 2 calls`. With an `elevated-risk` profile added, the same
  task logged `risk="elevated" tier="powerful" profile="elevated-risk"
  model=stub-elevated`. A high-risk heavy task could not run live: the stub
  sends no acceptance criteria, so delegation refuses it (unit-tested).
