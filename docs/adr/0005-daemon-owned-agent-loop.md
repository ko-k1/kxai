---
title: "ADR-0005: Daemon-Owned Agent Loop"
tags: [adr, decision, conversational-agent, daemon, tool-use, protocol]
related: [0004-conversational-agent.md, ../agents/conversational-agent.md, ../architecture/architecture.md]
glossary: [ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction, PendingConfirmations]
priority: required
reading_order: 5
---

# ADR-0005: Daemon-Owned Agent Loop

Status: **Current — accepted decision** as of 2026-11-20. Its client-held
transcript is superseded by [ADR-0015](0015-daemon-owned-conversations.md)
(accepted 2026-11-20, not built yet); until ADR-0015's S2 is built, this
record still describes the code.

> Amended the same day, after acceptance: see
> [Amendment (2026-09-22)](#amendment-2026-09-22). The accepted text below is
> unchanged; where the amendment disagrees with it, the amendment is current.

**Date:** 2026-09-22

Supersedes the client-side half of
[ADR-0004](0004-conversational-agent.md) Key Design Choice 2, and adopts its
Alternatives Considered 3 ("Chat as a daemon endpoint"), which that record
deferred as a later migration. Everything else in ADR-0004 stands: tool-use
over fixed commands, confirmation-first destructive operations, and coding
tasks staying on the task pipeline.

## Context

ADR-0004 gave every UI its own copy of the loop: each of the CLI, TUI, and GUI
constructed a `ConversationalAgent`, held the `mpsc` receiver of `ChatEvent`,
and executed tools in its own process. Three consequences followed.

A turn could not outlive the client that started it. `write_file` runs inside
the loop, so closing the CLI between a write and its commit left the workspace
half-changed with nothing left running to finish or roll back the transaction.

The loop was duplicated three times. `apps/cli` and `apps/tui` each carried
their own scheduling, confirmation, and error mapping, and the GUI was
expected to add a third — so a fix to tool-loop behavior had to land three
times to be real.

Tool execution was wherever the user happened to be. A client on one machine
talking to a daemon on another would read and write its own filesystem, not
the workspace the daemon serves.

The obstacle to moving the loop was `ChatEvent::ConfirmRequest`: it carries a
`tokio::sync::oneshot::Sender<ConfirmationAction>`, so the event type cannot be
serialized and cannot cross a connection.

## Decision

Run the loop, and every tool it calls, inside the daemon. Clients start a
turn, render what streams back, and answer confirmations by id.

### 1. A serializable twin of `ChatEvent`

`koteli-protocol` defines `ChatAgentEvent`, variant-for-variant with
`koteli_core::chat::ChatEvent` except that `ConfirmRequest` carries an `id`
instead of a reply channel. The conversion returns the sender beside the wire
event, so a caller must decide its fate explicitly rather than drop it by
accident.

### 2. Confirmations are parked, not sent

The daemon keeps each sender in a map keyed by `(session_id, confirmation_id)`
and resolves it when a client calls `chat_agent.confirm`. The sender is parked
*before* the request is published, so a client that answers the instant it sees
the request finds it waiting.

A parked confirmation expires after five minutes and is dropped, which the core
agent reads as a denial. Without the expiry, a client that requests a
destructive tool and then vanishes pins the turn's task and its open workspace
transaction indefinitely.

### 3. Agent steps ride the existing session stream

`ChatSessionDelta` gains an optional boxed `event`. An agent turn therefore
reuses the session's replay buffer, cursors, and attachment fan-out rather than
introducing a second stream to reconcile: a client that reconnects mid-turn
replays tokens and tool calls in exact order from one cursor sequence. The
field is boxed because a session retains thousands of deltas for replay and
only a handful carry an event.

### 4. The turn names its own workspace

`ChatAgentStartParams.root` is explicit. The daemon serves clients from any
directory, so inheriting the daemon's working directory would silently point
tools at the wrong tree.

### 5. Tool grants come from the profile, with shell withheld

A named profile's `ToolPermissions` are used verbatim. Without one, a turn gets
the interactive chat tool set — read, write, web — but never shell, because
shell is the one capability a per-call confirmation cannot bound. Writes stay
gated per call unless the caller passes `allow_destructive`.

## Rationale

- **One owner of tool execution.** The transaction boundary and the process
  that can complete it are now the same process.
- **Turns survive their client.** A turn is addressable by session id and
  replayable from a cursor, so reconnecting is an attach, not a restart.
- **One loop to fix.** Client code shrinks to rendering plus one RPC to answer
  a confirmation.
- **The wire stays backward compatible.** `event` is `#[serde(default)]` and
  skipped when absent, so a peer that predates this ADR still decodes
  text-only deltas from the plain completion path.

## Consequences

- `ChatAgentEvent`, `ChatSessionDelta`, and `ChatSessionDeltaFrame` are no
  longer `PartialEq`: the error payload wraps `LLMError` and tool arguments are
  free-form JSON. Tests compare encoded frames instead of values.
- Clients must send the full conversation with each turn — the daemon turn is
  stateless, and the agent's own tool messages stay daemon-side.
- A confirmation now has a deadline it did not have when the prompt and the
  loop shared a process.
- Migration is incremental. The CLI is migrated; the TUI keeps its client-side
  loop until its reducer is moved over, so both paths exist during the
  transition.

## Alternatives Considered

### 1. Make `ChatEvent` serializable by removing the reply channel

Replacing the `oneshot::Sender` with an id everywhere would have forced the
core agent to poll a confirmation store. Rejected: it pushes transport concerns
into `koteli-core`, which owns no I/O.

### 2. A second stream for agent steps

Keep text deltas on the session stream and publish tool calls on a new one.
Rejected: two streams have two cursors, and a client reconnecting mid-turn
would have to interleave them correctly to reproduce ordering the daemon
already knows.

### 3. Execute tools client-side, loop daemon-side

The daemon drives the conversation but asks the client to run each tool.
Rejected: it keeps the original failure — a client that exits mid-tool leaves
the workspace half-changed — while adding a round trip per call.

## Verification

- `crates/protocol/src/agent_loop.rs` — wire round-trips, including a
  `ConfirmRequest` that survives without its reply channel.
- `crates/application/src/daemon/chat/agent.rs` — a turn writes a file to the
  workspace, an unanswered confirmation expires into a denial, and an answer by
  id reaches the parked sender.
- `crates/application/src/daemon/chat.rs` — a profile-less turn may write but
  never shells out.
- `apps/cli/src/commands/chat/session.rs` — tokens accumulate into the reply,
  and a failed turn drains every remaining delta before reporting.

## Amendment (2026-09-22)

Recorded after acceptance, as the TUI moved onto daemon turns and review found
gaps in the accepted design. Each item states what it changes.

1. **The turn root is confined to the daemon's project** (extends Decision 4).
   The root must be the project root or a directory inside it; a relative root
   resolves against the project, and both sides are canonicalized so `..` and
   symlinks cannot step out. The daemon socket is unauthenticated loopback, so
   without this any local process could aim write-capable tools anywhere the
   daemon's user can write. A TUI connected to another project's daemon through
   the user-wide endpoint can no longer chat with tools in its own directory.
   Amended 2026-09-24: clients now authenticate with a per-start token
   ([ADR-0009](0009-authenticated-daemon-clients.md)); the confinement stays,
   since an authenticated client is still bounded by the daemon's project.
2. **The turn hands its history back** (replaces the Consequence "the agent's
   own tool messages stay daemon-side"). A client sends the prior conversation
   as `history` and the new turn as `messages`, kept apart so a failure rolls
   back only the turn. Every turn ends with `ChatAgentEvent::Transcript` — the
   whole conversation, tool calls and results included — published before
   `Done` and before the terminal state. A failed turn's transcript is the
   rolled-back conversation plus a `failed_turn`; a client retries by sending it
   back as `retry`, and the daemon checks its offsets against the history
   before the core agent slices with them.
3. **One agent turn per conversation.** A client can lose sight of a turn — a
   dropped connection looks like a failure — while the daemon runs it on. The
   daemon therefore refuses to start a turn while the conversation's previous
   agent turn is still running (`TurnInProgress`, reported as a conflict), so a
   retry cannot run the same prompt twice concurrently.
4. **A lost attachment is not a lost turn.** A client re-attaches from the last
   update it received, up to three consecutive tries, before reporting the turn
   lost. Sessions report `oldest_cursor`, the oldest update they still replay:
   a late observer attaches there instead of at 0, and a client that fell
   behind resumes there, since one turn can outgrow the bounded replay. The TUI
   no longer fails busy turns when its control connection drops; each turn's
   own stream decides.
5. **The shell follows the daemon's configuration** (tightens Decision 5). A
   turn's shell uses the configured `[agent_shell].mode` and `[agent_sandbox]`;
   the earlier composition inferred a host shell whenever no sandbox was set.
6. **The migration is complete** (replaces the incremental-migration
   Consequence). The TUI reaches turns through a `TurnLauncher`: production
   launches daemon turns, and tests run the core agent in-process against fake
   backends. Any attached client may answer a confirmation; the first answer
   wins, and a later step closes the prompt elsewhere. Clients no longer run
   tools — the TUI only reads their definitions to estimate its context — so
   `run_agent_task`, the TUI's client-side delegation tool, and the `@agent`
   mention that drove it are removed rather than moved.

Verification added for the amendment:

- `crates/application/src/daemon/chat.rs` — a root outside the project is
  refused, including through `..`; a retry must fit its history; a conversation
  takes one agent turn at a time.
- `crates/application/src/daemon/chat/agent.rs` — a turn ends with a transcript
  holding its tool traffic; a failed turn rolls back only itself and hands back
  its retry; a retry replays its prepared messages.
- `crates/application/src/daemon/chat/session.rs` — the snapshot names the
  oldest cursor a late client can attach at.
- `apps/tui/src/daemon/chat.rs` — a daemon turn starts, streams, and answers its
  confirmation on a separate connection; a dropped attachment resumes where it
  left off; a daemon that is gone is reported lost after bounded re-attaches;
  an observer attaches at the oldest retained update.
- `apps/tui/src/update/chat.rs` and `apps/tui/src/app/connection.rs` — quitting
  cancels the turns this TUI owns and leaves observed ones running; a daemon
  disconnect leaves a running turn to its own stream.

## Related documents

- [ADR-0004: Conversational Agent with Tool-Use](0004-conversational-agent.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Architecture](../architecture/architecture.md)
- [Security model](../core/security-model.md)
