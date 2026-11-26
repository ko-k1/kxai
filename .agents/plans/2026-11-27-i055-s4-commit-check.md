# I-055 S4 — the commit check over touched entities (plan)

Status: done — agreed 2026-11-27; built and seen live (T-255).

Builds item 5 of the [Semantic World core design](../../docs/semantic/semantic-world.md#semantic-world-core-design) (a cognitive transaction as a version check), as accepted: a definition the task touches that changed since the task read it refuses the commit, and the attempt retries; other definitions of a moved file still merge (I-036).

## Behavior

1. **Where**: the workflow already finds each written file that moved on since the task read it and merges it (`rebase`, I-036) with three versions in hand: what the task read (`base`), what it wrote (`ours`), and what is there now (`current`). Before merging, an **entity check** compares them: the entities the task touched (a block that differs between `base` and `ours`, or appeared or vanished) that also moved (differs between `base` and `current`). Any such entity refuses the merge.
   - WHY by content, not a version recorded at task start: the three versions say exactly what the task read and what changed since, for every attempt and retry, with nothing new persisted; the world version still names when each entity changed.
2. **Refusal**: the attempt fails a soft check `entities` (`entity rust:src/lib.rs::add#function changed at world v3 since this task read src/lib.rs`), alongside the existing stale-write result; the runtime retries from its checkpoint against the current file, as for any stale write. File entities are not compared (the file moving is what led here).
3. **Pieces**: an async `EntityConflicts` trait in `koteli-core` (no parser there); `TransactionalWorkflowDriver::with_entity_conflicts`; the world service implements it (`entities_of` on the three versions, versions from `entities.json`); bootstrap creates the world before the workflow and installs it. Without a world (no state directory) the workflow merges as today.
4. **Evidence**: the refused attempt's `entities` failure becomes evidence like any check (S3), and its retry `triggered_by` it.

## Files

`crates/core/src/{world/mod.rs, workflow.rs}`; `crates/infrastructure/src/workflow.rs`; `crates/application/src/{world.rs, world/tests.rs, daemon/bootstrap.rs}`; docs (semantic world, cognitive transaction, workflow), `CHANGELOG.md`, trackers.

No persisted or wire change.

## Tests (each seen failing first)

The world's conflict detection: same definition changed on both sides → conflict; different definitions → none; a definition the task added or removed that also changed → conflict; non-Rust files → none. The workflow: a moved file whose touched entity changed is refused with the `entities` check and not committed; a moved file whose other entity changed still merges; without the check, merging is as before. **Live**: a stub copy holds the worker's write while I edit the project by hand: an edit to the function the task touches → the first attempt is refused with `entities`, the retry merges; an edit to another function → merged on the first attempt (`rebased`).
