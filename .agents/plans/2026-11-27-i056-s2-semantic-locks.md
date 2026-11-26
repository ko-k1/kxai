# I-056 S2 — semantic locks and the scheduler (plan)

Status: done — agreed 2026-11-27; built and seen live (T-258).

Builds items 1 and 2 of the [definition-level consistency design](../../docs/core/consistency-model.md#definition-level-consistency-design-i-056).

## Behavior

1. **Locks** (`koteli-core::scheduler`): a `DefinitionLocks` trait, `locks(task) -> {file: {entity id}}`, asked once when a task is queued; the scheduler keeps the answer with the task and carries it into its running writes. A file absent from the answer is locked whole.
2. **Conflict rule**: two overlapping targets do not conflict when both are the same file and both tasks lock definitions there that are disjoint; any other overlap waits as today (directories, whole-file locks, a shared definition). Ancestors and descendants still never wait. The wait is logged with the held definitions.
3. **Deriving locks** (`koteli-application`): for each writable `.rs` target, read the file from the project through the path policy, extract its non-test definitions, and keep those whose name or `Owner::name` the description holds as a whole identifier; none named → that file is locked whole. A file that cannot be read → whole.
4. **Wiring**: bootstrap gives the scheduler the project's lock deriver (project repository mode; none in memory mode, where everything stays file-level).

## Files

`crates/core/src/scheduler.rs`; `crates/application/src/{world.rs or locks.rs, daemon/bootstrap.rs}`; docs (scheduler, consistency model), `CHANGELOG.md`, trackers.

No persisted or wire change.

## Tests (each seen failing first)

Scheduler: two tasks on one file with disjoint named definitions both dispatch; sharing one, the second waits; one with no named definition waits; a directory target still waits; related tasks never wait. Deriver: named function, `Owner::method`, a name only in a comment of the description still counts (documented), a test function is not lockable, non-Rust → whole. **Live**: a stub copy that holds each worker's write for 15 s; two `ask`s started together on `src/lib.rs` naming `first` and `last` → both workers hold at once (stub log); naming `last` twice → the second worker starts only after the first ends.
