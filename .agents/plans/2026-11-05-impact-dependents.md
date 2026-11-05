# Impact analysis S2: a commit tells running tasks that read its dependents

Status: complete — 2026-11-05

Initiative I-001 Slice S2 ([now](../../dev/now.md)), task T-080. Builds on S1
([impact stale reads](2026-11-05-impact-stale-reads.md)).

## Goal

When task A commits `x.rs`, every other running task B whose worker read a
file that names `x.rs` in the code graph (`module_graph` dependents: a `use`
or qualified path leading to `x.rs`), and did not read `x.rs` itself at the
committed version, is told it may be affected: its worker's notice, the
`TaskStale` event, and `task status` for B name the read file, the changed
file it depends on, and the line of the edge.

## Scope

- In: one hop of file dependents of the committed files, from the task code
  graph's current index; the S1 notice, event, attempt record, wire, and CLI
  line carry the edges.
- Out: transitive dependents, symbol-level impact, non-Rust files, crates as
  nodes, suspending or re-planning, chat-turn commits. A file whose index
  entry is missing (index not built yet, file skipped) gives no edges.

## Changes

| File | Change and why |
|---|---|
| `crates/shared/src/event.rs` | `ReadDependency { path, depends_on, line }`; `StaleRead.affected: Vec<ReadDependency>` and `Event::TaskStale.affected`, both `serde(default, skip_serializing_if = "Vec::is_empty")`; display names them. |
| `crates/core/src/agent.rs` | `BehaviorFactory::file_dependents(&self, paths) -> Vec<ReadDependency>`, default empty (like the other optional hooks). |
| `crates/core/src/runtime/outcome.rs` | `handle_committed` asks the factory once per commit; per reader, an edge counts when the reader read `path` (not itself changed) and did not read `depends_on` at the committed hash. A reader with stale paths or affected edges is notified as in S1. |
| `crates/application/src/code_graph/coupling.rs` | `CodeGraphService::file_dependents(paths)`: `IndexView::file_dependents` per Rust path, first site per dependent file; starts a refresh but never waits for it (WHY: runs in the runtime loop; a dependent's edge to an unchanged path is already in the index). |
| `crates/application/src/agent/factory.rs` | Implements the hook through its code graph. |
| `crates/agents/src/worker/steering.rs` | The notice adds "may be affected" lines: `y.rs uses x.rs (y.rs:3)`, re-check it. |
| `crates/protocol/src/task.rs`, `crates/application/src/daemon/tasks.rs` | `TaskStaleRead.affected` (optional) and its mapping. |
| `apps/cli/src/output/format.rs`, `apps/cli/src/output/events.rs` | `stale:` row and event line show the edges. |
| `docs/core/consistency-model.md`, `docs/semantic/world-state.md`, `docs/core/event-system.md`, `CHANGELOG.md` | Current behavior and limits. |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | Slice and task state. |

## Behavior and compatibility

- `TaskStale` gains optional `affected`; a `TaskStale` may now carry empty
  `paths` (only dependents changed). Additive; old clients ignore the field.
- `task status` wire: optional `affected` per stale entry.
- Persisted: task records' `AttemptTiming.stale[].affected`, optional,
  absent when empty; old records decode with it empty. No version bump (S1's
  pattern).
- The commit check is unchanged: a dependent read never fails
  `reads_unchanged`.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A commits `x.rs`; B read only `y.rs`, which uses `x.rs`: B is told with the edge, `TaskStale` carries it, B's attempt records it | runtime (fake factory's `file_dependents`) | B told / C read only an unrelated file → nothing |
| B also read `x.rs` at the committed version → the edge is not reported; a read file that the commit itself changed is not reported as a dependent | unit (outcome helper) | both cases |
| The code graph names `y.rs → x.rs` with its line, ignores non-Rust and unindexed paths | code graph test over a fixture project | edge found / none |
| The notice names the edge | steering unit | text |
| Wire and persisted shapes | protocol, task record | absent when empty, round-trips, old record decodes |
| `task status` and event lines | CLI format | rendered |

## Verification

Focused `cargo test` for shared, core, agents, application, protocol, cli;
hand mutants of the edge filter; the full gate; one live run through a
scratch daemon where B reads a dependent of the file A commits
([live-check-delegation](../skills/live-check-delegation/SKILL.md)).

## Risks and rollback

A stale index gives missing edges, never wrong blocking: the notice is
advisory. The dependents walk is O(indexed uses) per commit in the runtime
loop. Revert the commit to back out; every new field is optional.

## Approvals needed

- Persisted schema: optional `affected` on the stale entries of
  `AttemptTiming` in task records.

## Progress log

- 2026-11-05 — plan drafted under I-001's approval; user approved the
  persisted `affected` field.
- 2026-11-05 — implemented. `CodeGraphService::file_dependents` lives in
  `code_graph/dependents.rs` (new). Focused tests green; gate green: fmt,
  check, clippy (as `cargo-clippy clippy`: `cargo clippy` still resolves
  rustup's proxy, whose `ld.lld` wrapper points to a collected Nix path),
  workspace tests and doc tests without `koteli-gui`, every script check.
  Two hand mutants killed: dropping the "already read the committed
  version" skip (unit test), and notifying only on stale paths (runtime
  test). Live, with a stub holding B's first worker answer: B delegated
  `src/y.rs` (`use crate::x::go;` on line 2), A delegated `src/x.rs` and
  committed; daemon logged `a commit made the task's reads stale ...
  files=[] dependents=["src/y.rs"]`; B's next request carried "files that
  files you read depend on: src/y.rs (uses src/x.rs at line 2)"; both
  merged. `task status` for B: `Attempt 1 | committed; ...; affected:
  src/y.rs:2 uses src/x.rs (changed by task <A>)`; A shows none; `trace` for
  B: `stale, task <A> changed; affected: src/y.rs:2 uses src/x.rs`. `ask`
  prints no `TaskStale` line (it never rendered that event). Not observed
  live: a commit landing before the index is built (unit-tested only).
