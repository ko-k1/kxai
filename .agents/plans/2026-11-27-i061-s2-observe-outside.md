# I-061 S2 — observing edits made outside koteli (plan)

Status: done — agreed 2026-11-27; built and seen live (T-280). Stacked on #488 (S1).

Builds decisions 1 and 2 of the [design](../../docs/semantic/semantic-world.md#every-change-in-the-world-design-i-061).

## Behavior

1. `WorldService::observe(paths)`: for each path `entities.json` already tracks, the file's entities now (none when it is gone) are compared with the recorded ones; when any block changed, appeared, or vanished, the world advances by one version with commit `outside`, no session, those files, and those entities, which take the new version. Untracked paths are left alone (still `UNKNOWN … not tracked yet`). Nothing changed: no version.
2. At daemon start, after the world's version is loaded, every tracked file is observed; before each attempt's context is built, its target files are. A failure is logged and the daemon or attempt goes on.
3. `koteli-cli world status` marks such a version `outside koteli`.
4. Consequence: evidence recorded before the observed version reads `STALE` in a worker's Semantic World section (I-060 S3, unchanged).

## Files

`crates/application/src/{world.rs, agent/factory.rs, daemon/bootstrap.rs}`; `apps/cli/src/commands/world.rs` (the mark); docs (Semantic World "what exists today"), `CHANGELOG.md`, trackers.

Persisted: `outside` as a `world.jsonl` commit value (accepted in S1). No other change.

## Tests (each seen failing first)

`observe` records one version for a changed tracked file with only its changed entities, none for an unchanged one, ignores untracked paths, records a deleted file's entities as gone; a second observe of the same state records nothing; the CLI mark. **Live**: a scratch daemon; a task commits `src/lib.rs`; the file is edited by hand; on the next task its worker's Semantic World section shows the older evidence `STALE`, and `world status` lists `outside koteli`; a daemon restart after another hand edit records a version at start.
