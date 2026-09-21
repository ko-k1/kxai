---
title: "ADR-0005: Daemon-Owned Agent Loop"
tags: [adr, decision, conversational-agent, daemon, tool-use, protocol]
related: [0004-conversational-agent.md, ../agents/conversational-agent.md, ../architecture/architecture.md]
glossary: [ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction, PendingConfirmations]
priority: required
reading_order: 5
---

# ADR-0005: Daemon-Owned Agent Loop

Status: **Current accepted decision** as of 2026-09-22.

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

## Related documents

- [ADR-0004: Conversational Agent with Tool-Use](0004-conversational-agent.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Architecture](../architecture/architecture.md)
- [Security model](../core/security-model.md)
