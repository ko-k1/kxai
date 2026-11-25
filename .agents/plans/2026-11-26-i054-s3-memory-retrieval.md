# I-054 S3 — project memory in a worker's context (plan)

Status: done — agreed 2026-11-26 (with the cargo-test message fix); built and seen live (T-250).

Builds retrieval and the context block of the [project memory design](../../docs/semantic/semantic-memory.md#project-memory-design) (items 5 and 6). Stacked on #451 (S2).

## Behavior

1. **Retrieval** (`koteli-core::memory::relevant`, pure): given every item, the task's targets, their code-graph dependents (two hops, `file_dependents`), and each file's hash now — keep items resting on any of those files, drop `superseded` and stale ones (a file's hash moved on), order failures, then unknowns, then decisions, newest first within each; at most 8 items and 2 KB of lines.
   - Dependencies of the targets (what they use) are not available from the graph today (only dependents are); targets + dependents only, noted in the docs.
2. **Block** (`render`): `Project memory: what earlier tasks on these files taught, recorded by koteli (statements marked model:<role> quote a model). Earlier failures are what to avoid; they may not apply if the file changed since.` then one line per item `[failure · unverified · 2026-11-26 · task-…] Tests failed: … — src/lib.rs`. No relevant item → no block.
3. **Worker context** (`koteli-agents` `WorkerInput::with_project_memory`): an untrusted-data message (`worker_project_memory`) after the code map, only when the task may read, omitted with a note when the task's files already fill the context limit (as the code map is).
4. **Factory** (`koteli-application`): the behavior factory gets the memory store at bootstrap; for each worker attempt it lists the memory, asks the graph for dependents, reads hashes through the repository, and adds the block. A memory read error is logged and the attempt runs without it.
5. **Better failure messages** (`koteli-infrastructure::validation`): a failed command check whose stderr ends in cargo's `error: test failed, to rerun pass …` also carries stdout's failure lines (`---- <test> stdout ----`, `panicked at …`, assertion `left`/`right`), bounded as today. WHY: today a cargo test failure reaches the retry feedback and the memory as only `error: test failed, to rerun pass --lib`, without the test name or assertion; both the retry and a later task need them.

## Files

`crates/core/src/memory/{mod,tests}.rs`; `crates/agents/src/worker/context.rs`; `crates/application/src/agent/factory.rs`, `crates/application/src/daemon/bootstrap.rs`, `crates/application/src/memory.rs`; `crates/infrastructure/src/validation.rs`; docs (semantic memory, worker context in the agent docs), `CHANGELOG.md`, trackers.

No persisted or wire change.

## Tests (each seen failing first)

Retrieval (dependents included, superseded and stale dropped, order, 8-item and 2 KB bounds, nothing relevant → none); the worker message present after the code map, absent without read permission, omitted at the context limit; the factory adds it from a store; the cargo-test message keeps the test name and assertion; **live**: stub task 1 fails a test, a second task on the same file — its worker's first model request (stub log) carries `Project memory` with the first failure, including the test name.
