# I-054 S2 — the project memory store (plan)

Status: done — agreed 2026-11-26 (remove the old trait now); built and seen live (T-249).

Builds items, recording, the store, and `memory list` of the [project memory design](../../docs/semantic/semantic-memory.md#project-memory-design). Retrieval into workers is S3; staleness at retrieval and consolidation are S4 (listing shows `stale` already).

## Behavior

1. **Items** (`koteli-core::memory`, replacing the unused `MemoryStore` trait and `MemoryLayer`): `MemoryItem { memory_version: 1, id, kind: failure|decision|unknown, status: verified|unverified|superseded, statement, quote: Option<{text, by: "model:reviewer"}>, files: [{path, hash}], task, recorded_at }`, and a pure `items_from(record, file_hashes)` that derives them from a finished task record:
   - a `failure` per failed check of the last attempt (name and the system's message; a `Review` finding's quoted line as `quote`), files = the task's targets;
   - a `decision` for a merged task (description, committed files with their hashes, `verified` only when the verification state is `VERIFIED`);
   - an `unknown` per unresolved plan item (e.g. `coupling of the targets is unknown`).
   When a decision is recorded, earlier items on exactly its files become `superseded` (S4 extends this).
2. **Store** (`koteli-infrastructure::memory_store::FileMemoryStore`): `~/.koteli/runtime/<project-hash>/memory.jsonl`, one item per line, appended; rewritten through temp file, sync, rename when it passes 500 items (superseded dropped first, then oldest). A line with another version or unknown fields is skipped and logged, never deleted.
3. **Recording** (`koteli-application`): a `MemoryKeepingStore` wraps the task record store the runtime saves through (beside `PlanKeepingStore`); when a finished record is saved it derives the items, reading each target's current hash from the repository, and appends them.
4. **Listing**: `memory.list` RPC (`file?` filter) → items newest first, each with `stale` computed now (a file's hash moved on); `koteli-cli memory list [--file <path>] [--output json]`.

## Persisted and wire changes (agreed in S1)

`memory.jsonl` v1; `memory.list` RPC; `koteli-cli memory list`. Removing the unused `MemoryStore`/`MemoryLayer` Rust items: a public API removal of code nothing calls (ask: remove now, or deprecate for one release).

## Files

`crates/core/src/memory/mod.rs`; `crates/infrastructure/src/memory_store.rs`; `crates/application/src/daemon/{bootstrap,memory}.rs`; `crates/protocol/src/{method,memory}.rs`; `apps/kotelid/src/handler/dispatch.rs`; `crates/client/src/client.rs`; `apps/cli/src/commands/memory.rs` (+ wiring); docs (semantic memory, interaction model, execution runtime's runtime files), `CHANGELOG.md`.

## Tests (each seen failing first)

Item derivation (failed checks, merged decision verified/unverified, unresolved unknowns, a review quote kept as model output); the store's round trip, version refusal, compaction; supersession; the RPC fixture; the CLI text/JSON; **live**: a stub task that fails a check then a second that merges, `koteli-cli memory list` showing the failure then `superseded` and the decision.
