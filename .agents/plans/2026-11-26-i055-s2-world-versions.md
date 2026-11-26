# I-055 S2 — world versions and entities (plan)

Status: done — agreed 2026-11-26; built and seen live (T-253).

Builds items 1, 2, and the status/entity surfaces of the [Semantic World core design](../../docs/semantic/semantic-world.md#semantic-world-core-design). Evidence and causal edges (S3), the commit check (S4), and memory links (S5) come later; `world entity` shows no evidence yet.

## Behavior

1. **Commit hook** (`koteli-core::snapshot_pins`): `PinRegistry` gets a second, optional observer, `WorldObserver::committed(commit, files, session)`, told of *every* successful commit with files (task and chat), after the commit lock is released (as the chat listener is).
2. **Types and store** (`koteli-core::world`, `koteli-infrastructure::world_store`): `WorldVersion { world_version, at, commit, session?, files, entities }` lines in `world.jsonl` (version 1, newest 2,000 kept, rewritten durably past 2,200); `entities.json` (version 1) `{ id → { version, hash, path, kind, span } }`, rewritten durably on each version.
3. **World service** (`koteli-application::world`): on each commit, under its own lock, takes the next version (last line + 1; 0 before any), reads each committed file's new content, derives its entities (`file:<path>`; for `.rs`, every non-test symbol from `koteli_semantic::extract_rust` as `rust:<path>::<module path>::<Owner::name>#<kind>` with its line span and the hash of those lines), compares with `entities.json`, and records the version with the ids whose hash changed, appeared, or vanished (vanished ones are dropped from `entities.json`). A failure is logged; the commit stands.
4. **Reading**: `entity(id or path)` → the file's entities now (parsed from the current content), each with its stored version (0 when no commit since the world began changed it) and `changed: true` when its current hash differs from the stored one (an edit not yet committed through koteli).
5. **Surfaces**: `world.status` → `{ world_version, entities_tracked, latest: [last 10 versions] }`; `world.entity { id_or_path }` → `{ entities: [...] }`; `koteli-cli world status` and `koteli-cli world entity <id|path>` (`--output json`).

## Files

`crates/core/src/{snapshot_pins.rs, world/{mod,tests}.rs, lib.rs}`; `crates/infrastructure/src/{world_store.rs, lib.rs}`; `crates/application/src/{world.rs, lib.rs, daemon/{bootstrap,application}.rs}`; `crates/protocol/src/{world.rs, method.rs, lib.rs}`; `apps/kotelid/src/handler/dispatch.rs`; `crates/client/src/client.rs`; `apps/cli/src/{commands/world.rs, commands/mod.rs, lib.rs, gateway/{mod,daemon}.rs, help_snapshot.txt}`; docs (semantic world, interaction model, self-contained runtime files), `CHANGELOG.md`, trackers.

Persisted and wire changes as accepted in S1.

## Tests (each seen failing first)

Entity ids and spans from a source (owned methods, inline modules, tests left out); a body edit keeps the id and bumps the version, a rename makes a new id and drops the old; the observer fires for task and chat commits, not for a failed one; the store's round trip, trimming, and refusal of another version; RPC wire shape; CLI text and JSON; **live**: a stub task's commit takes the world from v0 to v1 with `file:src/lib.rs` and the changed function's entity, `world entity src/lib.rs` shows versions, a second commit reaches v2 and bumps only the changed entity.
