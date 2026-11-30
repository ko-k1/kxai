# S3 — everything else names a session `session`

Status: agreed — 2026-11-30 (user: "approve"); S3a in progress.

Part of [one session namespace](2026-11-30-session-namespace.md) (S1 #570,
#571; the session-wide allow #572; S2 the wire, #574). The user's terms: a
**session** is the per-working-unit container (title, mode, permissions, the
tasks and agents it owns, its turns); its **conversation** is the
user-and-model chat inside it (the messages); a **run** is one turn executing
in the daemon.

## Goal

After S3 a user, a script, a config file, a stored record, and a reader of
the code all say "session" for the unit and "conversation" only for the
messages — with every old spelling still read for one migration release.

## The rule for each mention

Rename where "conversation" means the **unit**: an id that names one, a
list of them, a command or option about one, a stored record, a config
table, a picker. Keep it where it means the **messages**: history, compaction
("compact conversation"), `/export` of the transcript, `conversation_trimmed_to`,
"the conversation so far", a worker's conversation, `ConversationalAgent`
(the agent that converses). Ambiguous cases are listed per slice below.

## Slices (one PR each, in this order)

The order puts what users see first and the large mechanical rename last, so
the user-visible slices are not held up by, or conflict with, it.

### S3a — words users see (TUI, GUI, CLI messages)

- TUI: `/sessions` becomes the picker's own command, `/conversations` (and
  `/session`, `/resume`, `/continue`, `/history`) its aliases; picker title
  "Select Session"; `/new` "Start a new session"; `/rename` "Rename this
  session"; `/agent`, `/graph`, `/status` descriptions; notices ("Deleted
  session: …", "Session no longer exists.", "Renamed session to …",
  "Delete this session?").
- GUI: the same commands and labels (`model.rs`), "Agent set to … for this
  session".
- CLI: text output words ("Sessions:", "(a turn is running on this session;
  following it)").
- Kept: "Compact conversation", "the transcript", messages about history.
- Tests: the TUI/GUI tests that pin the texts change with them; a test that
  `/conversations` still opens the picker. Behavior otherwise unchanged.
- Approvals: none beyond the agreed rename (no wire, persisted, or config
  change).

### S3b — CLI command and config table

- `koteli-cli session list` (and bare `session`) replaces `koteli-cli
  conversation`; `conversation` stays an alias for one release and prints a
  one-line deprecation note on stderr (stdout stays parseable). `chat
  --resume` help says session. JSON output: `sessions` and `session_id`
  (the `conversation` alias keeps its old JSON keys for the release).
- `koteli.toml`: `[sessions]` replaces `[conversations]` (`unattended`,
  `unattended_wait`, `automate_merge`); `[conversations]` is read with a
  warning for one release; both present → `[sessions]` wins with a warning.
  `config show`/`validate` and the seeded template use `[sessions]`.
- Files: `apps/cli/src/commands/conversation.rs` → `session.rs` (rename).
- Tests: alias and new command produce the same list (exit 0, parseable
  stdout); old config table honored with a warning, new one without; both →
  new wins.
- Approvals: CLI option rename (alias kept), config key rename (old accepted),
  file rename.

### S3c — the stored session

- Directory: `~/.koteli/runtime/<project-hash>/conversations/` →
  `sessions/`. Record: `conversation_id` → `session_id`, `schema_version`
  1 → 2.
- Migration, at the store's first use (where today's recovery runs): if
  `conversations/` exists and `sessions/` does not, copy it to
  `conversations.v1-backup/` once, then rename `conversations/` →
  `sessions/` (atomic on one filesystem). Records stay v1 on disk until their
  next write, which writes v2; a v1 record reads as before. Idempotent; a
  second daemon start does nothing. If the backup or the rename fails, the
  daemon logs why, keeps using `conversations/` for that run, and tries
  again at its next start — the sessions stay usable either way.
- Downgrade: an older daemon no longer finds the sessions (they moved), and
  refuses v2 records it might meet (`UnsupportedVersion`, upgrade message) —
  stated in the migration guide, with the backup's path to restore from.
- Code: `ConversationStore`/`ConversationRecord`/`ConversationError`/
  `ConversationSettings` → `SessionStore`/`SessionRecord`/`SessionError`/
  `SessionSettings` in `koteli-application` (internal), `conversations.rs` →
  `sessions.rs`, `conversation_api.rs` → `session_api.rs`; `TurnRecorder`'s
  field `session_id`.
- Untouched: the TUI's own store (`~/.koteli/session/`, already named so),
  the undo records, task records' `session` (already the session id).
- Tests (table-driven, fixtures): v1 directory migrated with backup; already
  migrated → no-op; both directories present → `sessions/` used, old left
  and warned; v1 record read and rewritten v2 on next write; v2 record
  refused by a v1-only decoder (pinned fixture); a migration failure keeps the
  sessions usable.
- Approvals: persisted schema change (directory, field, version), file
  renames.

### S3d — the Rust names (protocol, client, apps)

- `koteli-protocol`: the unit's types become `SessionSummary`,
  `SessionListResult`, `SessionUnreadable`, `SessionCreateParams`,
  `SessionIdParams`, `SessionRenameParams`, `SessionPermissionsParams`,
  `SessionDeletedResult`, `SessionMessagesParams`/`Result`,
  `SessionSendParams`, `SessionCompactParams`/`Result`, `SessionOutcome`;
  their fields `session_id`. `#[deprecated]` `pub type` aliases under the
  old names for one release (compatibility rule, Rust paths row).
- `session_wire` flips direction: the Rust types serialize the `session.*`
  shape; the legacy shape is produced only for the old method names.
- `koteli-client`: `session_list`, `session_messages`, `session_send`, … ;
  the `conversation_*` methods stay as `#[deprecated]` wrappers for the
  release.
- The run types (`ChatSession*`: start result, attach params, delta, get and
  resolve results) keep their names and Rust field `session_id` this step,
  because `chat_session.start` (a raw provider stream, not a session) shares
  them and keeps its wire; they are renamed when the old names go (S4),
  together with deciding that stream's future.
- Every call site in `apps/` and `crates/` follows; `UnattendedMode`,
  `ChatFailedTurn`, `ChatMessage` unchanged.
- Tests: the existing suites (mechanical rename); the golden fixtures now pin
  the Rust types against `session-*.json` and the legacy translation against
  `conversation-*.json`.
- Approvals: public API renames in `koteli-protocol` and `koteli-client`
  (deprecated aliases kept).

### S3e — the vocabulary in docs

- Glossary: **Session** (the unit; replaces "Chat Session"), **Conversation**
  (the messages of a session), **Run** (one turn executing), **Conversation
  Turn** → **Turn**.
- ADR-0015 title and text say session where they mean the unit (its file
  name stays: links); ADR-0012 already says session.
- `docs/agents/conversational-agent.md`, `interaction-model.md`,
  `docs/core/security-model.md`, README: the unit is a session.
- The migration guide gains S3a–S3c (commands, config table, storage,
  downgrade).
- Approvals: none (docs of agreed behavior); file names of docs unchanged.

## Verification (every slice)

Focused `cargo test` for the touched packages, `cargo check -p koteli-gui`,
the full gate; live where behavior changes: S3a the TUI in a pty (`/sessions`
and `/conversations` both open the picker; new notices on screen); S3b
`koteli-cli session list` and `conversation list` against a scratch daemon,
a scratch `koteli.toml` with each table; S3c a scratch home seeded with a v1
`conversations/` directory from today's build, the new daemon migrating it
(backup present, sessions listed, resumed, a turn writing v2).

## Risks and rollback

- S3c is the only one that moves user data: the backup copy and the
  read-v1-forever path make it recoverable; rollback is restoring
  `conversations.v1-backup/` and running the old build.
- S3d is large and mechanical: it goes last and alone, rebased just before
  merging, to keep conflicts with parallel work small.
- Each slice reverts on its own.

## Approvals needed

Listed per slice: CLI rename (S3b), config key rename (S3b), persisted schema
and directory change with migration (S3c), public API renames (S3d), file
renames (S3b, S3c). No new dependency, no security-boundary change.

## Progress log

- 2026-11-30 — Drafted after S2 (#574, open). Awaiting agreement on the
  slices, their order, and the S3c migration.
- 2026-11-30 — Agreed. S3a #575 (merged), S3b #576. S3c built on
  `feat-session-storage`: the store file is `chat/session_store.rs`, not
  `sessions.rs`, because `chat/session.rs` (a run) sits beside it. Live with a
  real pre-S3c build: its `conversations/` (v1) moved to `sessions/` with a
  two-record backup, a turn rewrote a record as v2 with `session_id`, a second
  start did nothing, and the old build then listed no sessions (the downgrade
  the guide covers). Next: S3d, the Rust names.
- 2026-11-30 — S3d built on `feat-session-rust-names`: the Session* types
  speak `session.*`; `session_wire` says per method which shape a Rust type
  speaks. Live across versions (new/old daemon x new/old client): ask, list,
  and resume all worked; the old `conversation.list` kept its shape. Next:
  S3e, the docs vocabulary.
- 2026-11-30 — S3e on `docs-session-vocabulary`: the glossary defines
  Session, Conversation, Run, and Turn (Chat Session and Conversation Turn
  point to them); the conversational agent, interaction model (GUI section
  whole), and security model say session for the unit and name `session.*`.
  Deviation: ADR-0015's text is not rewritten — accepted ADRs are immutable
  but for their Status line (`.agents/rules/docs.md`); the S2/S3c note that had
  been added below it moved into the Status line. Found, not changed (code,
  and the first is documented for scripts): `koteli-cli ask`'s stderr line
  `conversation <id>`, its wait notice `(conversation <id>)`, and `chat
  --resume`'s `no conversation … is stored`. S3 is done but for that choice;
  next is S4, removing the old names after the migration release.
