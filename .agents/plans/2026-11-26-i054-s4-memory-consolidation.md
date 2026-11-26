# I-054 S4 — superseding and trimming the project memory (plan)

Status: done — agreed 2026-11-26 ("Small S4, then close"); built and seen live (T-251).

S2 and S3 already show items `stale` once a file moved on, keep stale and superseded items from workers, and supersede earlier items on exactly a merged decision's files. Two gaps close here; no persisted or wire change.

1. **Supersession covers a superset**: a merged decision supersedes every earlier item (another task's, not yet superseded) whose files are all among the decision's files.
2. **Trimming prefers stale**: `MemoryStore::record` takes the files' hashes now; past 500 items it drops superseded items, then stale ones (by those hashes), then the oldest. `MemoryKeepingStore` hashes every file the memory names only when the record would pass the limit.

Files: `crates/core/src/memory/{mod,tests}.rs`, `crates/infrastructure/src/memory_store.rs`, `crates/application/src/memory.rs` (and the factory test's `record` call); docs, changelog, trackers. Tests seen failing first; live: a failure on `src/lib.rs` superseded by a task merging `src/lib.rs` and `src/extra.rs`.
