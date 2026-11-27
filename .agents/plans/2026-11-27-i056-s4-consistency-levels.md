# I-056 S4 — consistency levels at commit (plan)

Status: done — agreed 2026-11-27; built and seen live (T-260); an unknown profile value is ignored with a warning instead of refused (see the consistency model).

Builds item 4 of the [definition-level consistency design](../../docs/core/consistency-model.md#definition-level-consistency-design-i-056), as accepted: a project-wide level with a per-profile override.

## Behavior

1. **Levels** (`koteli-core::workflow::ConsistencyLevel`): `causal` (default: merge a moved file unless a touched definition moved, I-055 S4), `strong` (never merge a moved file: the attempt retries on the current file), `eventual` (text merge only, no definition check).
2. **Config**: `[consistency] level = "strong" | "causal" | "eventual"` in `koteli.toml` (unknown keys and values refused, as every section); `consistency = "…"` on an agent profile in `agents.toml` overrides it for tasks that profile runs (an unknown value refused at load, naming the profile).
3. **Workflow**: the driver takes the project level and the profiles' overrides; a task's level is its profile's, else the project's. `strong` turns a moved written file into the `writes_unchanged` failure, its message naming the level; `eventual` merges without asking the entity check; the `rebased` check names the level when it is not `causal`.
4. **Showing**: `koteli-cli status` (daemon status) names the project level beside the router and tester settings it already lists, if it lists them; otherwise the docs state where it is read.

## Files

`crates/core/src/{workflow.rs, agent.rs}`; `crates/infrastructure/src/{workflow.rs, agent_profiles.rs}`; `crates/application/src/daemon/{config.rs, bootstrap.rs}`; docs (configuration, consistency model, agent profiles), `CHANGELOG.md`, trackers.

No persisted or wire change.

## Tests (each seen failing first)

Config: each value read, default `causal`, a bad value refused; profile override read, a bad one refused. Workflow: for one moved file with a mergeable edit, `strong` refuses (`writes_unchanged` naming strong), `causal` merges, `eventual` merges without consulting the entity check, and `causal` with a conflicting definition refuses while `eventual` merges; a profile's level beats the project's. **Live**: the I-055 S4 race (a hand edit to `first` while a task changing `last` is held) under `strong` → retried then merged; under `eventual` with an edit to `last` itself → merged on the first attempt (no `entities` refusal); `causal` as in I-055 S4.
