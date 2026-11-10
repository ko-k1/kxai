# Stable snapshot reads S2: a task worker reads one version per model turn

Status: complete — 2026-11-10

Initiative I-006 Slice S2 ([now](../../dev/now.md)), task T-090. Design:
[stable snapshot reads](../../docs/core/consistency-model.md#stable-snapshot-reads-design),
accepted 2026-11-10 with all four decisions; the user then chose to leave
chat-turn commits to a later slice (S3).

## Goal

While a task worker runs, another task's commit does not change what the
worker reads for the rest of its model turn: a modified or deleted file
still reads as it was, a created one is absent. At its next turn the worker
sees the whole commit, with the stale notice it already gets.
`reads_unchanged` still guards its commit.

## Scope

- In: commit pre-images pinned into running task-worker overlays; reads,
  `exists`, `glob`, and a write's base version prefer them; the pin advances
  before each model turn; a per-worker byte cap.
- Out: chat-turn commits (they commit through their own per-turn repository;
  S3), notices for chat-turn commits, outside edits, rebase, rule SI,
  persisting pins, building the code map from the pin.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/repository.rs` | `WorkspaceRepository` keeps pins (path to old bytes or absence, tagged by commit); `read`, `exists`, `glob`, and `remember_original` consult them after the overlay's own files; `pin`, `unpin`, `advance`; a 32 MiB cap per overlay, past which its pins are dropped. |
| `crates/core/src/snapshot_pins.rs` (new), `crates/core/src/lib.rs` | `PinRegistry` (the running task workers' overlays, by agent) and `PinningRepository`, which wraps the shared repository: on commit, under its own lock, it reads each changed path's current bytes, pins them into every registered overlay, commits, and unpins on failure. |
| `crates/core/src/runtime/lifecycle.rs` | `with_pin_registry`: the runtime's `agent_reads` map becomes the registry's, so the overlays it already registers and removes are the ones pinned. |
| `crates/application/src/daemon/bootstrap.rs` | Wrap the shared repository in `PinningRepository`; give the runtime the registry. |
| `crates/agents/src/worker/context.rs`, `mod.rs`, `events.rs` | `CodeWorkerInput::with_pinned_reads(overlay)`; the loop observer calls `advance` in `before_model_turn`, after the mailbox's notices are applied. |
| `crates/application/src/agent/factory.rs` | Pass the worker's overlay with `with_pinned_reads`. |
| `docs/core/consistency-model.md`, `dev/gaps.md` | Current behavior and limits. |

## Behavior and compatibility

A task worker's reads within one model turn no longer move when another task
commits. No wire, persisted, config, CLI, or public protocol change; `Runtime`
and `CodeWorkerInput` gain builder methods (crate APIs inside the workspace).

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A pinned modified, deleted, and created file read, exist, and glob as before the commit; advance shows the new versions | unit (`repository.rs`) | `cargo test -p koteli-core pinned` |
| A staged path and an already pinned path are not re-pinned; the cap drops all pins | unit | same |
| A commit through `PinningRepository` pins registered overlays only, before the write; a failed commit unpins | unit (`snapshot_pins.rs`) | `cargo test -p koteli-core snapshot_pins` |
| The worker advances its pin before each model turn | unit (`agents` worker tests) | `cargo test -p koteli-agents pinned` |

## Verification

Focused checks and tests per crate, then the full gate. Live: a scratch
`kotelid` where one task commits while another worker is mid-turn, read from
the daemon log and journal; if the offline provider cannot place a commit
inside a turn, that part is reported UNVERIFIED with the unit tests as the
evidence.

## Risks and rollback

A pin missed under a race shows the new version, today's behavior. A pin
that is never dropped would hide a commit from a worker for its whole
attempt; `advance` on every turn and removal with the agent bound it.
Rollback: drop the wrapper in bootstrap.

## Approvals needed

None: no new dependency, no persisted schema, no deletion or rename.

## Progress log

- 2026-11-10: plan written; chat turns out of scope by user choice (A).
- 2026-11-10: built; planning the live check found that a worker reading a
  pinned file after the commit gets no stale notice (the notice is decided
  at commit from earlier reads). Added: the overlay records pinned reads,
  `advance` returns them, and the worker's next turn is told
  (`a_worker_that_read_a_pinned_version_is_told_at_its_next_turn`).
- 2026-11-10: full gate passed (10 steps). Live check, scratch `kotelid` with
  a stub model: worker B (target `src/b.rs`) started its turn, the stub held
  its answer 10 s while worker A committed `src/a.rs` (`{ 1 }` to `{ 2 }`);
  B's read in that turn returned `pub fn a() -> u32 { 1 }`; its next turn
  carried the pinned-read notice for `src/a.rs` and the daemon logged
  `pinned reads advanced … turn=1 dropped=1 read=["src/a.rs"]`; B read
  `{ 2 }`, and both tasks merged with no `reads_unchanged` failure.
  Chat-turn commits were not exercised (out of scope).
