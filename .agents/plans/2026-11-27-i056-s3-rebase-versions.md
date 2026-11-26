# I-056 S3 — rebase across world versions (plan)

Status: done — agreed 2026-11-27; built and seen live (T-259).

Builds item 3 of the [definition-level consistency design](../../docs/core/consistency-model.md#definition-level-consistency-design-i-056): each attempt names the world version it read, and a rebase names the versions it crossed.

## Behavior

1. **Clock**: a `WorldClock` trait in `koteli-core::world` (`version() -> u64`, cheap and synchronous); the world service keeps the current version in memory, loaded once at start and advanced with each commit.
2. **An attempt's base**: when the runtime starts an attempt it records `world_version` on its timing (`AttemptTiming.world_version`, optional within record version 1, accepted in S1), and passes it with the attempt's proposal (`Proposed.world_version`).
3. **Rebase**: when the workflow merges a moved file, its `rebased` check says `read at world vM, merged onto vK` (K the version current then); with a world but no base (an attempt from before) it says only the current version. The check is kept as evidence (I-055 S3) like any other.
4. **Showing**: the wire `TaskAttempt` gains optional `world_version`; `koteli-cli task status` shows `read at world vM` on each attempt line.

## Files

`crates/core/src/{world/mod.rs, workflow.rs, runtime/{timing,dispatch,mod}.rs}` and the places that build `AttemptTiming` or `Proposed`; `crates/infrastructure/src/workflow.rs`; `crates/application/src/{world.rs, daemon/bootstrap.rs}` and the task summary conversion; `crates/protocol/src/task.rs`; `apps/cli` task status line; docs (consistency model, task system), `CHANGELOG.md`, trackers.

## Tests (each seen failing first)

The attempt records the clock's version; an old record without the field still reads; the rebased message names both versions; the clock follows commits and survives a restart (loaded from `world.jsonl`); the wire shape with and without the field; the CLI line. **Live**: with a held worker (S4 of I-055's stub copy), a hand commit through another task lands meanwhile; the held task's attempt shows `read at world v1` and its `rebased` check `read at world v1, merged onto v2`.
