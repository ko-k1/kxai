# Chat undo S1: a chat undo pins what it reverts and notifies

Status: complete — 2026-11-10

Initiative I-009 Slice S1 ([now](../../dev/now.md)), task T-095. Design:
[stable snapshot reads](../../docs/core/consistency-model.md#current-limits),
the pins-plus-notice I-007 built for chat-turn commits. User decision
2026-11-10: reuse `TaskStaleByChat`, no schema change.

## Findings that shape the slice

- `UndoStore::undo` commits the inverse through a `FilesystemRepository` of
  its own (`chat_undo.rs` `apply`), outside the daemon's pin registry.
- A daemon turn pins through `PinningRepository::for_chat(base, registry,
  session, prefix)`, with `ChatService::turn_pins(root, conversation_id)`;
  the registry's listener publishes `TaskStaleByChat`.
- `undo_agent_turn` is `undo`'s only caller outside its module.

## Changes

- `chat_undo.rs`: `undo` takes a function from the record's root to
  `Option<ChatPins>`; `apply` wraps its repository in
  `PinningRepository::for_chat` when it gets pins.
- `daemon/chat.rs`: `undo_agent_turn` passes `turn_pins(root, conversation)`.
- Docs: consistency model limits, gaps row, CHANGELOG, now/tasks.

## Tests

- application: a worker reading a file across a pinned undo keeps the old
  version until it advances, and the listener hears the conversation and
  path; seen failing without the pins.

## Verification

Scratch `kotelid`, stub model: a task worker reads a file, a chat turn
changes it and is undone while the worker runs; the journal shows
`TaskStaleByChat` for the undo.

## Progress log

- 2026-11-10: plan written; I-009 approved.
- 2026-11-10: built; the new test was seen failing with the pins dropped in
  `apply` (`left: "before"`, `right: "turn"`, "pinned for the turn"). Full
  gate passed (10 steps).
- 2026-11-10: live check, scratch `kotelid` (stub model, project mode, no
  git): conversation `edit` wrote `notes.rs` (`// original` to `// chat
  version`); conversation `deleg` delegated it, and its worker read `// chat
  version` and stalled; `chat_agent.undo` for `edit` then answered
  `{"reverted": ["notes.rs"]}` and the file read `// original`. The journal
  holds one `TaskStaleByChat` `{"by_session": "edit", "paths": ["notes.rs"]}`
  at 14:32:30.644, after the task's creation (30.454) and the edit turn's
  end (29.420), so it is the undo's. `get_task` shows the first attempt with
  `chat_stale: [{"by_session": "edit", "paths": ["notes.rs"]}]`, a failed
  `reads_unchanged` and `retried`; the task then merged. UNVERIFIED live: the
  worker reading the pinned version mid-turn (the stub's worker does not read
  again in that turn; unit-tested), the TUI's `/undo`, and the `koteli-cli
  task status` text (the session cannot run the CLI with a scratch `HOME`).
