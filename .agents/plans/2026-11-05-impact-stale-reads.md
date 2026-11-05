# Impact analysis S1: a commit tells running tasks their reads went stale

Status: complete — 2026-11-05

Initiative I-001 Slice S1 ([now](../../dev/now.md)), task T-079.

## Goal

When task A commits, every other running task whose worker read a file the
commit changed, at a version the commit replaced, is told at once: its worker
gets a notice naming the files before its next model turn, the event stream
carries `TaskStale`, and `task status` for it shows the stale files and the
committing task.

## Scope

- In: task commits through the runtime (`handle_committed`), code workers'
  overlay reads, worker steering, the attempt record, `task status`, the CLI
  event line.
- Out: chat-turn commits and edits outside the daemon (no runtime commit to
  hook), dependents through the code graph (S2), suspending or re-planning,
  reads made only by a command in its private copy, resumed workers' reads
  from before a restart, world versions, symbols.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/repository.rs` | `WorkspaceRepository::base_reads()`: every file read from the base with its last-read hash, staged or not (a staged file whose base moved conflicts too). |
| `crates/core/src/agent.rs` | `AgentBehavior::read_log() -> Option<Arc<WorkspaceRepository>>`, default `None`, like `authority()`. |
| `crates/core/src/runtime/dispatch.rs` | Register the behavior's read log per agent beside its authority, under the same running-agent check; drop it where authority is dropped. |
| `crates/core/src/runtime/outcome.rs` | `handle_committed` gets the committed changes; for each other running task's agent whose read log holds a changed path at a hash other than the committed content's, send it `Message::StaleReads`, record a `StaleRead` on its running attempt, publish `Event::TaskStale`. |
| `crates/core/src/runtime/timing.rs` | `AttemptTiming.stale: Vec<StaleRead { by_task, paths }>`, `serde(default, skip_serializing_if = "Vec::is_empty")`. |
| `crates/shared/src/message.rs` | `Message::StaleReads { by_task, paths }` (in-process mailbox). |
| `crates/shared/src/event.rs` | `Event::TaskStale { task_id, agent_id, by_task, paths }`, its `task_id()`/`agent_id()` arms and display. |
| `crates/agents/src/worker/steering.rs` | A `StaleReads` message adds a pending notice for the next model turn: which files, which task committed them, read them again before finishing. |
| `crates/application/src/agent/factory.rs` | `Authorized::read_log` returns the worker's overlay. |
| `crates/protocol/src/task.rs`, `crates/application/src/daemon/tasks.rs` | Wire attempt gains optional `stale`; mapped from the attempt. |
| `apps/cli/src/output/format.rs`, `apps/cli/src/output/events.rs` | `task status` shows `stale: x.rs (task <id> committed)` per attempt; the event line for `TaskStale`. |
| `docs/core/consistency-model.md`, `docs/semantic/world-state.md`, `docs/core/event-system.md` | Current behavior and limits; what exists today; the new event. |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | Slice and task state. |

## Behavior and compatibility

- New event `TaskStale` on the stream: additive; the typed client skips
  unknown events.
- `task status` wire: optional `stale` per attempt, absent when empty.
- Persisted: task records' `AttemptTiming` gains optional `stale`, absent when
  empty; old records read as empty. No record version bump (same pattern as
  `usage`).
- The commit check is unchanged: a stale task that does not re-read still
  fails `reads_unchanged` and retries as today.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A commits `x.rs` while B, which read `x.rs`, runs: B's mailbox gets `StaleReads{x.rs, A}`, `TaskStale` is published, B's running attempt records it | runtime | new runtime test / B read only `y.rs` → nothing sent or recorded |
| B re-read `x.rs` after A's commit (hash equals committed content) → not stale | unit (outcome helper) | hash-equal case / hash-differs case |
| The notice reaches the next model turn | worker steering unit | pending message names files and task |
| Wire and persisted shapes | protocol / task record | `stale` absent when empty, round-trips when set; old record without it decodes |
| `task status` line | CLI format | renders `stale:` row |

## Verification

`cargo check`/`cargo test` for core, shared, agents, application, protocol,
cli; mutants on the stale computation; the full gate; one live run through a
scratch daemon with two delegations sharing a file
([live-check-delegation](../skills/live-check-delegation/SKILL.md)); the
mock provider cannot be steered into overlapping reads deterministically, so
the live run may only show the notice if timing lines up — say so if not.

## Risks and rollback

Notices to an agent whose mailbox is gone are dropped (the task is ending).
The runtime holds read logs only while agents run. Revert the commit to back
out; the persisted field is optional.

## Approvals needed

- Persisted schema: optional `stale` on `AttemptTiming` in task records.

## Progress log

- 2026-11-05 — plan drafted; user approved I-001 and the persisted field.
- 2026-11-05 — implemented. Focused tests green; gate: fmt, check, clippy
  (run as `cargo-clippy clippy`: `cargo clippy` resolved rustup's proxy in
  `~/.cargo/bin`, whose `ld.lld` wrapper points to a collected Nix path),
  workspace tests without `koteli-gui` (its test binary needs `-lxcb`, absent
  from this shell), doc tests, and every script check passed. Six hand
  mutants of the stale check, its recording, registration, and the steering
  notice all killed (the deletion one after adding a deleted empty file).
  Live: B read `src/x.rs` and held a turn; A committed `src/x.rs`; daemon
  logged `a commit made the task's reads stale ... files=["src/x.rs"]`, B's
  next turn carried the notice, B re-read and committed; `task status` for B:
  `Attempt 1 | committed; ...; stale: src/x.rs (changed by task <A>)`; A shows
  none. Next: S2 (dependents through `module_graph`), after the feedback
  checkpoint.
