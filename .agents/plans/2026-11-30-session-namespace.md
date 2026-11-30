# One `session` namespace; the TUI renames and deletes through the daemon

Status: in progress — 2026-11-30 (S1 agreed)

## Goal

The unit of work a user opens, lists, renames, resumes, and deletes is a
**session** — wire, storage, CLI, clients, docs — as OpenCode, Claude Code,
and Codex call it; and renaming or deleting one in any client changes the
daemon's copy, so it does not come back or keep its old title.

## Decisions (user, 2026-11-30)

- Approved as a breaking change, in this order: fix rename/delete first, then
  rename the namespace.
- The two words are not synonyms. A **session** is the per-working-unit
  container (title, mode, tasks and agents it owns per ADR-0012, its turns);
  its **conversation** is the user-and-model chat inside it (the messages).
  S2/S3 rename what is the unit (`conversation.list|rename|delete|create`,
  the record, `koteli-cli conversation`) to `session`, and keep
  "conversation" for the messages (e.g. a session's conversation is paged,
  compacted, sent to).
- `session` is the one namespace for the unit: the live-run
  `chat_session.*` methods fold into `session.*` operations keyed by the
  session id rather than getting a name of their own; the live run's id
  becomes internal (or a `run_id` inside results).

## Steps

| Step | Outcome | PR |
|---|---|---|
| S1 | TUI rename/delete (picker F2/Ctrl+D and `/rename`) go through `conversation.rename`/`conversation.delete` | #570 |
| S2 | Wire: `session.*` methods replace `conversation.*` and `chat_session.*`; old names accepted as aliases for one release; migration guide | plan before code |
| S3 | Storage, CLI (`koteli-cli session …`, `conversation` alias), clients, docs, glossary | plan before code |
| S3 (clients) | Slash commands and UI words for the unit: `/sessions` becomes the picker's own name (today an alias of `/conversations`, which becomes the alias), `/new` "Start a new session", `/rename` "Rename this session", picker title, notices ("Deleted session: …", "Session no longer exists."), GUI commands and labels, `koteli-cli chat --resume` help; "conversation" stays only where the messages are meant (`/compact`, `/export`, history) | with S3 |
| S4 | Aliases removed after one release | — |

## S1 plan

### Scope

- In: `crates/client/src/client.rs`, `apps/tui/src/daemon/conversation.rs`
  (and its `mod.rs` re-export), `apps/tui/src/app/chat/daemon_list.rs`,
  `apps/tui/src/app/chat/session.rs`, `apps/tui/src/update/chat/session_picker.rs`,
  `docs/agents/conversational-agent.md`, `CHANGELOG.md`.
- Out: any rename of `conversation` (S2/S3); GUI and CLI rename/delete
  commands (neither has one today); daemon changes (its handlers already
  work).

### Changes

| File | Change and why |
|---|---|
| `crates/client/src/client.rs` | Add `conversation_rename(id, title)` and `conversation_delete(id)`, as the other `conversation_*` calls. |
| `apps/tui/src/daemon/conversation.rs` | `rename_daemon_conversation` / `delete_daemon_conversation`: `Ok(None)` when the daemon has no such method or no such conversation (an older daemon, a local-only session), the daemon's error text otherwise (`TurnInProgress` included). |
| `apps/tui/src/app/chat/daemon_list.rs` | `PendingDaemonEdit` beside `PendingDaemonOpen`: one rename or delete in flight, polled in `poll_daemon_conversations`; on success apply the same change locally and to `daemon_conversations`. |
| `apps/tui/src/app/chat/session.rs` | `delete_chat_session`: a session the daemon may have (listed by it, or any session while connected) is deleted there first, then locally; a daemon-only one no longer fails with "Conversation no longer exists"; not connected → local-only sessions delete locally, listed daemon ones refuse with "not connected". |
| `apps/tui/src/update/chat/session_picker.rs` | Rename submits through the daemon the same way; a daemon-only session can be renamed. |
| `docs/agents/conversational-agent.md` | The picker paragraph: rename and delete change the daemon's copy. |
| `CHANGELOG.md` | `Fixed` entry under `[Unreleased]`. |

### Behavior and compatibility

- Deleting a session in the picker deletes the daemon's record; it no longer
  reappears as a `daemon` row. A running turn refuses the delete with the
  daemon's reason.
- Renaming changes the daemon's title, so the GUI and `koteli-cli
  conversation list` show it; a daemon-only session can be renamed and
  deleted.
- Wire: none — the methods exist. An older daemon (`MethodNotFound`) falls
  back to the local change, as today.
- Public API: two new `koteli-client` methods (additive).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| Delete of a daemon-only session removes it from the picker and sends `conversation.delete` | TUI app + fixture daemon (pattern of `a_conversation_another_client_started_is_listed_and_opened`) | listed → gone after settle / daemon answers `TurnInProgress` → still listed, warning shown |
| Delete of a local session also deletes the daemon's copy, so a re-list does not bring it back | same | daemon received `conversation.delete` with the id / not connected + daemon-listed → refused, both kept |
| Rename of a daemon-only session sends `conversation.rename` and shows the title | same | title shown / daemon error → old title kept, error shown |
| Older daemon without the methods | `daemon/conversation.rs` fixture | `MethodNotFound` → `Ok(None)` and local change applied |

### Verification

`cargo check -p koteli-client -p koteli --all-targets`, `cargo test -p koteli`,
the full gate. Live: a scratch `kotelid` (own `HOME`, `mock` provider), a
session created with `koteli-cli ask`, the TUI driven in tmux to rename and
delete it, then `koteli-cli conversation list` shows the new title, then no
entry. If tmux driving fails, that part is reported UNVERIFIED.

### Risks and rollback

Delete becomes asynchronous; a lost answer would leave the picker waiting —
the pending edit clears on a closed channel as the open does. Rollback:
revert the PR; no data format changes.

### Approvals needed

- Public API addition: `DaemonClient::conversation_rename` and
  `conversation_delete` in `koteli-client`.

## S2 plan — the wire speaks `session.*`

Status: agreed 2026-11-30 (user: "yes"); built on `feat-session-namespace-wire`.

As built, where it differs from the draft below (each narrower or equal):

- The Rust wire types and fields keep their names this release; the new
  methods are the old ones with their JSON renamed by
  `koteli_protocol::session_wire`. `Conversation*` → `Session*` moves to S3,
  with the storage and internals it shares a vocabulary with.
- A client knows the daemon speaks `session.*` from
  `daemon_status.features` (`session_methods`), not from a `MethodNotFound`
  retry: no failed request against an older daemon, and the test fakes that
  play one keep passing unchanged.
- `session.run` answers both `chat_session.get` (by `run_id`) and
  `chat_session.resolve` (by `session_id`); `session.attach` and
  `session.confirm` take `run_id`, or `session_id` for the newest run.
- `session.undo` names the turn by `run_id` (the run `chat_agent.start`
  returned), not a separate `turn_id`.
- An old name is logged once per daemon, not once per connection.

### Method mapping

The unit is the session; its conversation is the messages. A method about
the unit takes the session's name; one about the messages says so.

| Today | S2 | Params change |
|---|---|---|
| `conversation.create` | `session.create` | — |
| `conversation.list` | `session.list` | result `conversations` → `sessions` |
| `conversation.get` | `session.messages` | pages the session's conversation |
| `conversation.send` | `session.send` | — |
| `conversation.compact` | `session.compact` | — |
| `conversation.rename` / `.delete` / `.permissions` | `session.rename` / `.delete` / `.permissions` | — |
| `chat_session.attach` | `session.attach` | keyed by the **session** id; the daemon attaches to its current or last run |
| `chat_session.cancel` | `session.cancel` | session id |
| `chat_session.get` | `session.run` | session id → the last run's retained terminal state |
| `chat_session.resolve` | folded into `session.attach` | (it only mapped a session to its newest run) |
| `chat_agent.confirm` / `.undo` / `.input` | `session.confirm` / `.undo` / `.input` | session id + prompt/turn id |
| `chat_agent.start` | `session.import` | the one-release import path (history replaces the stored conversation) |
| `chat_session.start`, `chat_completion*` | unchanged | raw provider streams, not sessions |

Field names in the new methods: `conversation_id` → `session_id`; today's
`session_id` (the opaque live-run id) → `run_id`, returned in results but
never needed to address a session. Types: `Conversation*` wire types become
`Session*` (`SessionSummary`, `SessionListResult`, …) with `pub type`
aliases under the old names for one release.

### Compatibility (rules/compatibility.md, RPC row)

- The daemon accepts every old method name with its **old param and result
  shapes** for one release (old decoders kept: today's `session_id` means a
  run there, so a serde alias cannot map it), and logs one deprecation
  warning per method per connection.
- Clients (TUI, GUI, CLI, `koteli-client`) send only the new methods; against
  an older daemon a new method answers `MethodNotFound`, and the client falls
  back to the old name once — the same fallback pattern S1 used.
- Golden fixtures in `crates/protocol/tests/compatibility.rs` for both
  spellings of every renamed method.
- Migration guide: `docs/migrations/2026-12-session-namespace.md` (mapping
  table above, removal release).
- Events already say `session` (`ChatTurnStarted { session, turn_id }`): no
  change.

### Out of S2

Storage paths and record field names, `koteli-cli conversation` →
`session`, slash commands and UI words, glossary and ADR-0015 wording (S3);
removing the old names (S4).

### Files (by area)

`crates/protocol` (method.rs, conversation.rs → session.rs with
re-exports, chat.rs run ids, tests/compatibility.rs); `apps/kotelid/src/handler`
(dispatch both spellings, deprecation log); `crates/application/src/daemon/chat`
(attach/cancel/get by session id; the service API renamed with old names
delegating); `crates/client` (new calls, fallback); `apps/tui`, `apps/gui`,
`apps/cli` gateways (call sites only); `docs/agents/interaction-model.md`
RPC table, `docs/adr/0015…` status note, the migration guide, `CHANGELOG.md`.

### Tests

| Behavior | Check |
|---|---|
| Every new method answers; every old one still answers with its old shape | kotelid handler table test over both spellings / an unknown method still `MethodNotFound` |
| `session.attach` by session id reaches the running turn and the last finished one | application test / an unknown session → `NotFound` |
| A new client against an old-only daemon falls back once | client test with a fake daemon answering `MethodNotFound` / a daemon error other than that is not retried |
| Golden fixtures for both spellings | protocol compatibility test |
| Live: TUI, GUI-less CLI `ask`/`chat --resume` against a new daemon; the previous release's `koteli-cli` against the new daemon | scratch daemon runs |

### Approvals needed

Wire break with a one-release bridge (every renamed method and field), public
API renames in `koteli-protocol` and `koteli-client` (aliases kept), a new
migration guide.

## Progress log

- 2026-11-30 — Root cause found: no client calls `conversation.rename` or
  `conversation.delete`; the TUI changes only `~/.koteli/session/`. User
  approved the breaking `session` rename and the order above. S1 plan drafted;
  awaiting agreement.
- 2026-11-30 — S1 agreed; the user set the terms: a session is the working
  unit, its conversation the user-and-model chat in it. S1 built on
  `fix-tui-session-rename-delete`: rename and delete go to the daemon first;
  F2 and the picker count now use the merged list. Seven app tests against a
  fake daemon, each seen failing with the routing forced local. Live: a
  scratch `kotelid` with two `koteli-cli ask` conversations, the real TUI in a
  pty deleted one and renamed the other; `koteli-cli conversation list` then
  showed only `Renamed live`. Next: S2 plan (wire `session.*`).
