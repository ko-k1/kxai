# Chat-turn commits S1: a chat turn's commit pins and notifies like a task's

Status: complete — 2026-11-10

Initiative I-007 Slice S1 ([now](../../dev/now.md)), task T-091. Design:
[stable snapshot reads](../../docs/core/consistency-model.md#stable-snapshot-reads-design),
decision 3 ("chat-turn commits notify too"). Scope choice 2026-11-10: pins
plus an additive stale-read notice (new event, optional record and wire
fields); task commits unchanged.

## Goal

Under `kotelid`, when a chat turn commits, every running task worker keeps
reading the versions the commit replaced for the rest of its model turn,
gets the pinned-read notice at its next turn, and is told at once which
files it had read went stale, the same as after a task commit.

## Scope

- In: `PinningRepository` for chat turns (with the turn root's prefix), a
  commit listener the runtime implements, the runtime's stale-read notice
  for a chat commit, a new event and mailbox message, an optional attempt
  record field and wire field, the CLI event line, the worker notices'
  wording, docs.
- Out: chat undo (it commits through its own repository), edits outside the
  daemon, pins across a whole attempt, rule SI, rebase, the code map from the
  pin, TUI/GUI task-detail rows for chat stale reads (the wire field carries
  them; follow-up), standalone chat.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/snapshot_pins.rs` | `CommitListener` trait and `PinRegistry::set_listener`; `PinningRepository::for_chat(inner, registry, session, prefix)` pins paths under `prefix` and, after a successful commit, hands the listener the committed files (project-relative path, new-content hash or `None`). Proposals keep each change's hash. |
| `crates/core/src/runtime/mod.rs`, `lifecycle.rs`, `outcome.rs`, `timing.rs` | `RuntimeHandle` implements `CommitListener` through a `ChatCommitted` command; `notify_stale_reads` takes a source (task or chat session); a chat commit's notice goes to the mailbox, the running attempt's new `chat_stale` list, and `Event::TaskStaleByChat`. |
| `crates/shared/src/event.rs`, `message.rs` | `ChatStaleRead { by_session, paths, affected }`, `Event::TaskStaleByChat`, `Message::ChatStaleReads`. |
| `crates/core/src/state_delta.rs` | The new event is classified like `TaskStale` (a progress delta). |
| `crates/agents/src/worker/steering.rs`, `events.rs` | Notice for a chat commit; the pinned-read notice says "a commit (another task's or a chat turn's)". |
| `crates/application/src/chat_tools/mod.rs` | `turn_workspace` takes an optional `ChatPins` (registry, session, project-relative prefix) and wraps the turn's base repository with it. |
| `crates/application/src/daemon/chat.rs`, `bootstrap.rs` | The daemon passes its registry to chat turns and sets the runtime handle as the registry's listener. |
| `crates/protocol/src/task.rs`, `crates/application/src/daemon/tasks.rs` | Optional `chat_stale` on an attempt's wire timing, mapped from the record. |
| `apps/cli/src/output/events.rs` | Event line for `TaskStaleByChat`. |
| `docs/core/consistency-model.md`, `docs/core/event-system.md`, `dev/gaps.md` | Current behavior and limits; the new event; the row. |

## Behavior and compatibility

Additive only. New event variant (older clients skip it: unknown-event
tolerance, S2b). New optional `chat_stale` in persisted attempt timing and in
wire attempt timing (`serde(default)`, skipped when empty): older records
load, older clients ignore it. `TaskStale`, `StaleRead`, and task commits
are unchanged. No migration guide: nothing breaks.

## Tests

| Behavior | Boundary | Check |
|---|---|---|
| A chat commit pins replaced versions, under the turn's prefix, and calls the listener with project-relative paths and hashes; a failed commit unpins and does not call it | unit (`snapshot_pins`) | new tests |
| A chat commit tells a running worker which files it read went stale, records it on the attempt, publishes `TaskStaleByChat`; a worker that read nothing changed hears nothing | runtime | new test in `runtime` |
| The worker turns `ChatStaleReads` into a notice naming the session's files | unit (`steering`) | new test |
| A daemon chat turn's write reaches a running worker's overlay as a pin | daemon integration (`chat.rs`) | new test |
| Records and wire with `chat_stale` round-trip; without it they load | unit | serde tests |
| Live | acceptance | scratch daemon, mock provider (verification below) |

## Verification

`cargo check`/`cargo test` for core, shared, agents, application, protocol,
cli; the full gate; then a scratch daemon on a temp project: start a task
whose worker reads `src/a.rs`, have a chat turn commit `src/a.rs` while it
runs, and read the worker's notices and `task status` from the journal and
CLI. What the mock provider cannot stage is reported as UNVERIFIED.

## Risks and rollback

A chat commit now takes the registry's commit lock, so it waits for a task
commit in flight (short). Path prefix mistakes would pin the wrong path: the
unit test pins under a non-empty prefix. Rollback: revert the commit; no
data migration.

## Approvals needed

Persisted and wire field additions: approved by the user 2026-11-10 (scope
choice). No new dependency, no deletion or rename.

## Progress log

- 2026-11-10: plan written.
- 2026-11-10: built. Found while exploring: a chat turn's paths are relative
  to its turn root, so `for_chat` takes the root's prefix below the task
  repository. `TaskStale` is a progress delta, so `TaskStaleByChat` is too.
  Each new test was seen failing with its change removed.
- 2026-11-10: full gate passed (10 steps, after one Clippy `type_complexity`
  fix). Live check, scratch `kotelid` with a scenario stub
  (`stub_chat_commit.py` in the session scratchpad): the worker for
  `src/b.rs` read `src/a.rs` (`{ 1 }`), its model call was held 12 s while a
  second `koteli-cli ask "WRITE"` chat turn committed `src/a.rs` (`{ 2 }`);
  the worker's read in that turn returned `{ 1 }` (pinned); its next turn
  carried both notices ("A turn of chat … just committed changes to files
  you read: src/a.rs" and the pinned-read notice); it read `{ 2 }` and
  merged. Daemon logged `a commit made the task's reads stale … by=chat …`
  and `pinned reads advanced … read=["src/a.rs"]`; `task status` showed
  `stale: src/a.rs (changed by chat …)`, also after a daemon restart.
  Not exercised live: a worker that does not re-read and fails
  `reads_unchanged` (covered by the existing unit test), chat undo (out of
  scope).
