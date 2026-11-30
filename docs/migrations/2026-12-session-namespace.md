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
  old names with an older daemon — no failed request first.
- The Rust names follow (see below); `koteli_protocol::session_wire` produces
  the old shape for the old method names.

## The Rust names

A session's own types in `koteli-protocol` are renamed, and speak the
`session.*` shape (`session_id`, a list's `sessions`):

| Before | Now |
|---|---|
| `ConversationSummary`, `ConversationListResult`, `ConversationUnreadable` | `SessionSummary`, `SessionListResult`, `SessionUnreadable` |
| `ConversationOutcome` | `SessionOutcome` |
| `ConversationCreateParams`, `ConversationIdParams`, `ConversationRenameParams`, `ConversationPermissionsParams`, `ConversationDeletedResult` | `SessionCreateParams`, `SessionIdParams`, `SessionRenameParams`, `SessionPermissionsParams`, `SessionDeletedResult` |
| `ConversationGetParams`, `ConversationGetResult` | `SessionMessagesParams`, `SessionMessagesResult` |
| `ConversationSendParams`, `ConversationCompactParams`, `ConversationCompactResult` | `SessionSendParams`, `SessionCompactParams`, `SessionCompactResult` |
| their `conversation_id` field, a list's `conversations` | `session_id`, `sessions` |

`koteli-client`'s `conversation_get`, `_list`, `_send`, `_compact`,
`_rename`, `_delete`, `_permissions`, and `_read_all` are `session_messages`,
`session_list`, `session_send`, `session_compact`, `session_rename`,
`session_delete`, `session_permissions`, and `session_read_all`. The old type
names are `#[deprecated]` aliases and the old methods `#[deprecated]` wrappers
for one release: code on them compiles, with a warning naming the new one.

A run's types keep their names and their `session_id` (the run) this release:
`ChatSessionStartResult`, `ChatSessionAttachParams`, `ChatSessionDelta`,
`ChatSessionResult`, `ChatSessionResolveResult`, and the `ChatAgent*` params.
`chat_session.start`, a raw provider stream that is not a session, shares
them; they are renamed when the old names go.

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

## Where the daemon keeps sessions

| Before | Now |
|---|---|
| `~/.koteli/runtime/<project-hash>/conversations/<id>.json` | `~/.koteli/runtime/<project-hash>/sessions/<id>.json` |
| a record's `conversation_id`, `schema_version: 1` | `session_id`, `schema_version: 2` |

The move happens by itself, the first time the new daemon opens a project's
sessions:

1. `conversations/` is copied once to `conversations.v1-backup/` (through a
   staging directory, so a copy cut short is never taken for the backup).
2. `conversations/` is renamed to `sessions/`.
3. Each record stays as it was (version 1, still read) until its next change,
   which writes it as version 2.

If the copy or the rename fails, the daemon logs why, keeps using
`conversations/` for that run, and tries again at its next start; no session
is lost either way. If both directories exist (a `conversations/` made again
after the move), `sessions/` is used and the other is left untouched, with a
warning.

**Going back to an older daemon**: it looks in `conversations/`, which no
longer exists, and refuses a version-2 record it meets (`conversation "<id>"
was written with schema_version 2; this daemon reads up to 1: upgrade koteli
to open it`). To downgrade, stop the daemon and copy
`conversations.v1-backup/` back to `conversations/` in that project's runtime
directory; sessions changed after the move are only in `sessions/`.

## What to do

- A script or integration calling the daemon over TCP: switch to the
  `session.*` names and field names above before the next release.
- A script calling `koteli-cli conversation`: call `koteli-cli session`, and
  read `session_id` from its JSON.
- A script reading `koteli-cli ask`'s first stderr line (`conversation <id>`):
  read the `session <id>` line that now follows it; the first goes with the
  old names. A script matching `ask`'s wait notice reads `(session <id>)`,
  and the daemon's errors about a session say `session`, not
  `conversation` (`no session "<id>" is stored`).
- A `koteli.toml` with `[conversations]`: rename the table to `[sessions]`.
- A tool that reads the daemon's session files: read `sessions/` and
  `session_id`.
- Nothing else for TUI, GUI, or `koteli-cli` users: the move is automatic.

## Removal

The old method names, their shapes, `session_wire`'s legacy direction, the
client's older-daemon path, `koteli-cli conversation`, `[conversations]`,
`ask`'s `conversation <id>` stderr line, and the deprecated Rust aliases and
wrappers are removed in the release after this one.

## Related documents

- [Interaction model](../agents/interaction-model.md) — the RPC table, both spellings.
- [ADR-0015](../adr/0015-daemon-owned-conversations.md) — the daemon owns sessions.
- [Conversational agent](../agents/conversational-agent.md) — what a session keeps.
