---
title: Session namespace migration
tags: [migration, compatibility, protocol, rpc, sessions]
related: [../agents/interaction-model.md, ../adr/0015-daemon-owned-conversations.md, ../agents/conversational-agent.md]
priority: required
reading_order: 12
---

# Session namespace migration

Status: **Current — migration for the release in which the wire names a
session `session`** as of 2026-11-30.

The unit of work a user opens, lists, renames, resumes, and deletes is a
**session**, as other agent harnesses call it; its **conversation** is the
user-and-model chat inside it; a **run** is one turn executing in the
daemon. The wire said `conversation_id` for the session and `session_id` for
the run. The `session.*` methods say `session_id` and `run_id`.

## What changed

| Before | Now |
|---|---|
| `conversation.create`, `.list`, `.send`, `.compact`, `.rename`, `.delete`, `.permissions` | `session.create`, `.list`, `.send`, `.compact`, `.rename`, `.delete`, `.permissions` |
| `conversation.get` | `session.messages` (a page of the session's conversation) |
| `chat_session.attach` | `session.attach` — by `run_id`, or by `session_id` for the session's newest run |
| `chat_session.get` / `chat_session.resolve` | `session.run` — by `run_id` / by `session_id` |
| `chat_session.cancel` | `session.cancel` |
| `chat_agent.confirm`, `.input`, `.undo` | `session.confirm`, `.input`, `.undo` |
| `chat_agent.start` (the history import) | `session.import` |
| `conversation_id` (the session) | `session_id` |
| `session_id` (a run: start results, delta frames, `chat_session.get`, confirm, undo) | `run_id` |
| `conversations` in a list | `sessions` |

Unchanged: `chat_session.start` and `chat_completion*` (raw provider
streams, not sessions); every other field, every result field not named
above, events (`ChatTurnStarted` already says `session`), messages, and the
stored records on disk. `conversation_trimmed_to` in an undo result keeps its
name: it is about the conversation, the messages.

## Compatibility for one release

- A daemon of this release lists `session_methods` in
  `daemon_status.features` and answers both spellings. An old name keeps its
  old request and result shapes exactly, and the daemon logs once per method
  that a client still uses it.
- `koteli-client`, and so the TUI, GUI, and `koteli-cli`, uses the
  `session.*` names only with a daemon that lists `session_methods`, and the
  old names with an older daemon — no failed request first. Their Rust API
  is unchanged.
- The Rust wire types keep their names this release (`ConversationSummary`,
  `ChatSessionStartResult`, …); `koteli_protocol::session_wire` renames their
  JSON on the wire.

## The CLI command and the config table

| Before | Now |
|---|---|
| `koteli-cli conversation [list]` | `koteli-cli session [list]`; `--output json` names each `session_id` |
| `[conversations]` in `koteli.toml` (`unattended`, `unattended_wait`, `automate_merge`) | `[sessions]`, same keys |

For one release `koteli-cli conversation` still runs the list: it prints
`koteli-cli conversation is now koteli-cli session; …` on stderr and keeps
its JSON's `conversation_id`. `[conversations]` is still read, with a warning
in the daemon's log and from `koteli-cli config validate` (on stderr, or
`warnings` in its JSON); when both tables are set, `[sessions]` applies and
`[conversations]` is ignored with a warning.

## What to do

- A script or integration calling the daemon over TCP: switch to the
  `session.*` names and field names above before the next release.
- A script calling `koteli-cli conversation`: call `koteli-cli session`, and
  read `session_id` from its JSON.
- A `koteli.toml` with `[conversations]`: rename the table to `[sessions]`.
- Nothing else for TUI, GUI, or `koteli-cli` users.

## Removal

The old method names, their shapes, `session_wire`'s legacy direction, the
client's older-daemon path, `koteli-cli conversation`, and `[conversations]`
are removed in the release after this one.

## Related documents

- [Interaction model](../agents/interaction-model.md) — the RPC table, both spellings.
- [ADR-0015](../adr/0015-daemon-owned-conversations.md) — the daemon owns sessions.
- [Conversational agent](../agents/conversational-agent.md) — what a session keeps.
