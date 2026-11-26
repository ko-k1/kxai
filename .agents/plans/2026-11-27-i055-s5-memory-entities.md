# I-055 S5 — project memory linked to entities (plan)

Status: done — agreed 2026-11-27; built and seen live (T-256).

Builds item 6 of the [Semantic World core design](../../docs/semantic/semantic-world.md#semantic-world-core-design): memory items name the definitions they are about, and a worker gets the items about the definitions its files use, not only the items on its files.

## Behavior

1. **Links** (`MemoryItem.entities`, optional, accepted in S1: an older daemon skips such a line):
   - a `decision` names the definitions its commit changed (its commit evidence's `about`, S3);
   - a `failure` names the definition at each `path.rs:<line>` its check message points to (a compiler error's `--> src/a.rs:12:5`, a panic's `at src/a.rs:6:22`), found in that file as it is when the task ends; test code is no entity, so a failing test's own line names none.
   WHY by location: the message is the system's, and its file and line say which definition failed; lines from the attempt's own content can be a few lines off the file's, which the docs state.
2. **Retrieval by entity**: besides items on a task's files and their dependents (S3 of I-054), a worker gets items whose `entities` are defined in a file its targets depend on (the code graph's one-hop `file_dependencies`) and named in a target's text, e.g. an item about `add` in `src/math.rs` reaches a task on `src/app.rs` that calls `add`. Same bounds (8 items, 2 KiB), failures first.
3. **Showing**: `memory.list` items gain optional `entities`; `koteli-cli memory list` prints them (`· about add`).

## Files

`crates/core/src/memory/{mod,tests}.rs`; `crates/application/src/{memory.rs, agent/factory.rs, code_graph/dependents.rs}`; `crates/protocol/src/memory.rs`; `apps/cli/src/commands/memory.rs`; docs (semantic memory, semantic world, worker agent), `CHANGELOG.md`, trackers.

## Tests (each seen failing first)

Location parsing and definition lookup (a compiler line inside a function → that function; a test line → none; another file); a decision's entities from commit evidence; old lines without `entities` still read; retrieval by entity through a dependency, and not when the target does not name it; the wire shape with and without `entities`; CLI text. **Live**: a task on `src/math.rs` whose change breaks `add` (compiler error inside `add`) records a failure about `add`; a second task on `src/app.rs`, which calls `add`, has that failure in its worker's `Project memory` block (stub log), and a task on an unrelated file does not.
