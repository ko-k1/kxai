# "Allow for this session" lasts for the session

Status: in progress — 2026-11-30 (agreed)

Part of [one session namespace](2026-11-30-session-namespace.md): the user's
terms apply — a session is the working unit, its conversation the chat in it.

## Goal

Answering a destructive-tool confirmation with "allow for this session"
lets every later turn of that session run destructive tools unasked, in any
client and after a daemon restart, until the user revokes it. Today the
allow is forgotten when the turn ends: the daemon builds each turn's loop
from the client's `allow_destructive` (`turn_config`), and the loop's own
`allow_destructive = true` (`crates/core/src/chat.rs`) dies with it.

## Decisions (user, 2026-11-30)

- The grant is saved with the session (survives restarts), and gets a revoke
  command.
- Labels say "session": TUI `Per-conversation` → `This session`; GUI
  `Allow for this conversation` → `Allow for this session`.

## Scope

- In: the destructive-tool confirmation only (`park_recorded`'s path).
- Out: the merge gate and worker questions — `AllowSession` there still
  approves one answer, as today; `allow_destructive` config files; the
  `session` rename itself (S2/S3); GUI revoke (it shows the state only if
  cheap, else UNVERIFIED follow-up).

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/daemon/chat/conversations.rs` | Record gains `destructive_allowed: bool` (`serde(default)`, skipped when false — as `turns` was added, no version bump: an older daemon that drops it on rewrite fails closed and asks again). Store methods `allow_destructive(id, bool)`. `summary()` carries it. |
| `crates/application/src/daemon/chat/agent.rs` | `park_recorded`: an `AllowSession` answer saves the grant through the turn's recorder before the turn sees the answer. |
| `crates/application/src/daemon/chat/conversation_api.rs`, `daemon/chat.rs` | A stored turn starts with `params.allow_destructive \|\| record.destructive_allowed`; the existing `PreAllow` decision is announced for it, so the trail says why nothing was asked. |
| `crates/protocol/src/conversation.rs`, `method.rs` | `ConversationSummary.destructive_allowed` (optional, default false); new `conversation.permissions` `{conversation_id, destructive_allowed}` → summary, to revoke (or set). Fixtures pin both. |
| `apps/kotelid/src/handler/conversation.rs`, `dispatch.rs` | Thin handler for the method. |
| `crates/client/src/client.rs` | `conversation_permissions(id, bool)`. |
| `apps/tui/…` | Button label; `/permissions` shows whether this session allows destructive tools and `/permissions reset` revokes it (today the command only prints guidance). |
| `apps/gui/src/model.rs` | Labels. |
| `docs/core/security-model.md`, `docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`, `CHANGELOG.md` | The grant's lifetime, where it is stored, how to revoke. |

## Behavior and compatibility

- Behavior: after "allow for this session", later turns of the same session
  do not ask before destructive tools — in every client, after a restart —
  until `/permissions reset`. Another session still asks.
- Wire: additive (`destructive_allowed` field, `conversation.permissions`
  method); an older daemon answers `MethodNotFound`, which the TUI reports.
- Persisted: additive optional field; records without it read as not
  allowed.

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| After `AllowSession`, the next turn of that session runs a destructive tool unasked | application, daemon with `mock`/scripted backend | no `ConfirmRequest` on turn 2 / a second session's turn 2 still asks |
| The grant survives a store reopen (restart) | store | reopened record allows / a record without the field reads as not allowed |
| `conversation.permissions` revokes | kotelid handler | the next turn asks again / unknown session → `NotFound` |
| `/permissions` and `/permissions reset` | TUI with fake daemon | shows the state, sends the revoke / older daemon → message |
| Gate and worker questions are unchanged | application | `AllowSession` on the gate grants nothing later |

Each seen failing against today's behavior.

## Verification

Focused `cargo test` for application, protocol, kotelid, koteli; the full
gate; live: scratch `kotelid` with a scripted model that calls `write_file`
on two turns — turn 1 answered "this session" from `koteli-cli`/TUI, turn 2
not asked, `conversation list` shows the grant, restart, turn 3 not asked,
`/permissions reset`, turn 4 asked.

## Risks and rollback

A grant outlives the user's memory of it: the summary field and
`/permissions` make it visible, and every unasked turn records `PreAllow`.
Rollback: revert; records with the field read fine on the old code (ignored).

## Approvals needed

- Security boundary: when destructive tools run unasked.
- Persisted schema: additive `destructive_allowed` on the session record.
- Wire/public API: `ConversationSummary.destructive_allowed`, the
  `conversation.permissions` method, `DaemonClient::conversation_permissions`.

## Progress log

- 2026-11-30 — Cause found (per-turn loop state). User chose "saved with the
  session" with a revoke command. Plan drafted.
- 2026-11-30 — Agreed and built on `feat-session-wide-allow`. `/approvals`
  became an alias of `/permissions`. Tests: agent (kept with the session /
  allow once keeps nothing; a kept allow runs unasked), service (reaches the
  next turn, not another session's; revoked; unknown → NotFound), store
  (survives reopen; old record asks; revoke leaves no field), wire, protocol
  fixture, TUI `/permissions` (show + reset, older daemon, usage). The three
  application tests failed with the change switched off. Live: stub model
  writing a file each turn; TUI answered "This session" once, its next turn
  ran unasked; after a daemon restart a `koteli-cli chat --resume` turn ran
  unasked; `/permissions reset` cleared the record and the next CLI turn was
  asked `Allow write_file?`. Not separately tested: the merge gate's
  `AllowSession` (that path never reaches `park_recorded`).
