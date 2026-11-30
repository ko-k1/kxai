---
title: "ADR-0015: The Daemon Owns Conversations, and Every Client Can Share One"
tags: [adr, decision, daemon, protocol, conversational-agent, clients, sessions]
related: [0005-daemon-owned-agent-loop.md, 0009-authenticated-daemon-clients.md, 0012-sessions-own-orchestration.md, ../agents/conversational-agent.md, ../architecture/architecture.md, ../core/security-model.md]
glossary: [ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction]
priority: required
reading_order: 15
---

# ADR-0015: The Daemon Owns Conversations, and Every Client Can Share One

Status: **Partial — accepted decision; Decisions 1 to 8 built in every
client; the remote session it designs is not built** as of 2026-11-24 (I-045 S2: the conversation store and the
`conversation.*` methods; S3a: quitting the TUI detaches, and a reopened TUI
catches up from the stored conversation; S3b: unattended mode, without
`PromptResolved`, which comes with S5; S4a: compaction and undo in the daemon,
the TUI on `conversation.send`; S4b: `UserMessage` and `PromptResolved` with
the attach `events` list, rendered by the TUI; S4c: `koteli-cli chat --resume`
and `conversation list`; S4d: the GUI lists, opens, and follows conversations;
S5: the typed `Prompt`, answered in text by the GUI and `koteli-cli`; S6: seen
live, a TUI quitting mid-turn and `koteli-cli` answering a worker's question;
I-046 S1: the TUI lists the daemon's conversations; S2: every client shows
and switches the unattended mode; S3: the TUI shows a worker's question and
quits while a prompt is open; S4: automated merge-gate and worker-question
answers published as `PromptResolved`; S5: seen live, a TUI answering a
conversation `koteli-cli` left waiting). Accepted by the user
([decisions](#decisions-accepted-2026-11-20)); I-045 S3 to S6 build the rest.
It supersedes the client-held transcript of
[ADR-0005](0005-daemon-owned-agent-loop.md) (Consequence "clients must send
the full conversation", Amendment item 2) and nothing else of it; clients
still send the transcript until they move to `conversation.send`.

Since 2026-11-30 the wire names what this ADR calls a conversation a
**session** — the unit of work — and keeps "conversation" for the chat
inside it: the `conversation.*` methods are `session.*`, the session is
`session_id`, and a turn's run is `run_id`
([session namespace migration](../migrations/2026-12-session-namespace.md));
the old names are answered for one release. The store this ADR decides is
`~/.koteli/runtime/<project-hash>/sessions/` since then, its record
`schema_version: 2` with the id as `session_id`; the decision text below keeps
the names it was accepted with.

**Date:** 2026-11-20

## The user's intent

In the user's words (2026-11-20), kept so the meaning is not lost in
paraphrase:

> basically tui cli gui things, web dashboard is not included, and also keep
> llm working on daemon even exit client, so this behavior like opencode
> server and client. session are able to connect multiple client spaces, make
> this to more easier feature secure remote session.

And, earlier the same day, the question feature this includes: a worker's
`ask_human` question answered in text from every client, not only the TUI.

Read together:

1. The **daemon** holds each conversation, as an opencode server holds its
   sessions; a client is a view onto it.
2. A model turn **keeps running** when the client that started it exits.
3. **Several clients** (the TUI, `koteli-cli`, the GUI; not the web
   dashboard) can attach to one conversation at once.
4. Whatever the daemon asks a human reaches **every attached client in one
   shape**, and each can answer it.
5. The design keeps a **secure remote session** a small step away, without
   building it.

## Context

What exists on 2026-11-20, checked in code:

- **The loop and its tools already run in the daemon**
  ([ADR-0005](0005-daemon-owned-agent-loop.md)). A client starts a turn over
  `chat_agent.start` and renders a `ChatSessionDelta` stream it attaches to by
  cursor. A turn's stream belongs to `ChatService`, not to the connection
  that started it, so dropping a connection never cancels the turn
  ([daemon transports](../architecture/architecture.md#daemon-transports)).
- **The conversation is the client's.** `ChatAgentStartParams` carries
  `conversation_id`, the prior `history`, and this turn's `messages`
  (`crates/protocol/src/agent_loop.rs`). Every turn ends with
  `ChatAgentEvent::Transcript`, which the client must send back as `history`
  next time. The daemon keeps no conversation: `ChatService` maps a
  conversation id to its newest turn stream (`conversation_sessions`,
  `crates/application/src/daemon/chat.rs`), in memory, and drops a finished
  stream 15 minutes after its last access (`CHAT_SESSION_TTL`), with at most
  4,096 deltas of replay (`CHAT_SESSION_REPLAY_CAPACITY`,
  `crates/application/src/daemon/chat/session.rs`). A daemon restart loses
  every stream.
- **Each client keeps its own copy.** The TUI persists sessions under
  `~/.koteli/session/` (`SessionStore`, `apps/tui/src/session/`), user-wide,
  across projects. `koteli-cli chat` keeps its history in memory
  (`apps/cli/src/commands/chat/session.rs`). The GUI starts and cancels
  turns through its gateway (`apps/gui/src/gateway.rs`). No call lists
  conversations: a client can follow only one whose id it already holds,
  which the TUI does through `chat_session.resolve`.
- **Quitting cancels.** The TUI cancels the turns it started when it quits
  (`QUIT_CANCEL_GRACE`, `apps/tui/src/runtime.rs`,
  `apps/tui/src/app/chat/sync.rs`) and leaves observed ones running.
- **One turn at a time, first answer wins.** The daemon refuses a second turn
  while a conversation's turn runs (`TurnInProgress`). Any attached client may
  answer a confirmation by id over `chat_agent.confirm`; the first answer
  wins, and a later step closes the prompt elsewhere (ADR-0005 Amendment
  items 3 and 6). An unanswered confirmation expires after 300 s
  (`CONFIRMATION_TIMEOUT`, `crates/application/src/daemon/chat/agent.rs`).
- **Every prompt is a `ConfirmRequest { id, name, details }`.** A tool
  permission, the merge gate (`merge_unverified`), and a worker's question
  (`ask_human`) differ only by `name`. The answer is a
  `ChatConfirmationAction`; `AskAgent { message }` carries text. The TUI can
  send text; the GUI shows an `AskAgent` reply but cannot send one
  (`apps/gui/src/model.rs`); `koteli-cli ask` answers every prompt itself,
  allowing with `--yes` and denying otherwise (`apps/cli/src/commands/ask.rs`)
  ([who can answer](../core/adaptive-orchestration.md#asking-the-delegating-human-mid-task-design)).
- **An unknown event breaks an older client.** `ChatAgentEvent` is an
  internally tagged enum with no catch-all, carried in `ChatSessionDelta.event`
  (`crates/protocol/src/chat.rs`): a new variant fails the whole frame for a
  client built before it. Request envelopes carry `protocol_version` (1)
  (`crates/protocol/src/envelope.rs`); attachments declare nothing.
- **Clients are local.** TCP is loopback, every connection authenticates first
  with one per-start token that only the daemon's user can read
  ([ADR-0009](0009-authenticated-daemon-clients.md)), and a turn's `root` is
  confined to the daemon's project. TUI attachments read local files and send
  their content as untrusted-data messages
  ([security model](../core/security-model.md)).
- **"Session" already names two things.** `chat_session.*` is one turn's
  stream; [ADR-0012](0012-sessions-own-orchestration.md)'s session is the
  user's conversation that tasks belong to. This record calls the durable
  thing a **conversation**, keyed by the `conversation_id` clients already
  send, and leaves `chat_session` meaning a turn's stream.

## Decision

### 1. The daemon keeps each conversation

The daemon stores every conversation of its project under
`~/.koteli/runtime/<project-hash>/conversations/<conversation-id>.json`: a
versioned record (`schema_version: 1`) of its title, creation and update
times, the model and thinking-level choice, the messages (tool calls and
results included, as `Transcript` holds them today), and the last turn's
outcome (`completed`, `failed` with its `failed_turn`, `cancelled`, or
`interrupted`). It is rewritten whole after each turn, through a temp file,
flush, sync, and rename ([durable files](../../.agents/rules/rust.md)).
Nothing is evicted automatically; a client deletes a conversation.

WHY per project, under the runtime directory: a daemon serves one project, a
turn's tools are confined to it, and its tasks, journal, and checkpoints live
there already. WHY whole-file rewrites: one turn's end is the only writer, and
a conversation is read whole to resume it; an append log would need its own
compaction for the same reads.

### 2. A turn sends only what is new

`conversation.send` starts a turn on a stored conversation with only this
turn's `messages` (or a `retry` of its last failed turn) and the same choices
`chat_agent.start` takes (profile, model profile, thinking level, permissions);
the daemon supplies the history. `conversation.list`, `conversation.get`
(messages by offset, so a long conversation pages), `conversation.create`,
`conversation.rename`, and `conversation.delete` complete the set, as typed
`RpcMethod`s.

`chat_agent.start` with `history` keeps working for one migration release, as
an **import**: the client's history replaces the stored one, the turn runs,
and the daemon stores its transcript. An older client therefore keeps its
behavior, and a newer TUI resumes a conversation that exists only in its local
store by importing it once.

### 3. A turn outlives its clients; only an interrupt stops it

Closing an attachment, or the client, detaches. A turn stops only through an
explicit interrupt (`chat_session.cancel`, the TUI's `Esc` on a
running turn). Quitting a client no longer cancels its turns; it says, once,
that the turn keeps running and how to stop it.

A daemon that stops while a turn runs stores that conversation as
`interrupted`, with the rolled-back transcript and its `failed_turn`, so a
client offers to retry it, as a failed turn's transcript does today.

What a prompt does while nobody can answer it is the conversation's
**unattended mode** (Decision 4).

### 4. Unattended mode: observing or automation

The user, on 2026-11-20: "when client not connected, wait for long time
basically there is needed to additional option for automation or observing
work differential user usages". Each conversation has one of two modes, set
when it is created or with any `conversation.send`, and defaulting to
`[conversations] unattended` in `koteli.toml`:

- **`wait`** (the default; a human observes the work). A prompt waits for a
  human. While a client is attached, the 300 s answer timeout applies as now.
  While no client is attached, the prompt waits up to
  `[conversations] unattended_wait` (default 24 h), and the conversation is
  listed as `awaiting you`; a client that attaches sees the prompt from replay
  and its 300 s start then. Past the wait it is answered "no answer" (a
  denial for a tool, the merge refused, a question unanswered), and the
  conversation's last outcome says so.
- **`automate`** (nobody is expected to answer). No prompt waits: a tool
  permission is allowed when the turn's profile grants the tool (as
  `allow_destructive` does) and denied otherwise; the merge gate follows
  `[conversations] automate_merge` (`refuse`, the default, or `merge`); a
  worker question is answered "no human is available; continue with your best
  judgment and say what you assumed". Each answer is published as
  `PromptResolved` with `by_client: "automation"` and kept in the
  conversation, so a client that attaches later sees what was decided for it.

WHY a long wait, not forever: a waiting turn holds its task slot and its open
workspace transaction, the reason ADR-0005 gave prompts a deadline; 24 h
covers a night away, and the setting lets a user choose. WHY automation still
refuses an ungranted tool: the profile's grants are the boundary a human set
in advance, and automation never widens them.

### 5. Several clients share one conversation

Any authenticated client may attach to any conversation of the project and
see the same stream from a cursor. While no turn runs, any attached client may
send the next message; while one runs, `conversation.send` is refused
(`TurnInProgress`, as now). A turn starts with a `UserMessage` event carrying
its messages (attachments as their names and sizes) and which client sent it,
so every client renders the same conversation. The first answer to a prompt
wins, and a `PromptResolved` event closes it in every other client.

### 6. One typed prompt event

Everything the daemon asks a human is one event:

```text
Prompt {
  id,
  kind: tool_permission { tool } | merge_gate { task_id, verification }
      | worker_question { task_id },
  title, details,
  answers: [allow_once, allow_session, allow_dir, deny],   // those that apply
  accepts_text: bool,                                       // true for a question
}
PromptResolved { id, answer_kind, by_client }
```

The answer stays `chat_agent.confirm` with a `ChatConfirmationAction`; text is
`AskAgent { message }`, which a `worker_question` and a `tool_permission`
accept. Each client shows the answers the event lists, and a text box when
`accepts_text` is set.

### 7. New events go only to clients that ask for them

`chat_session.attach` gains an optional `events` list naming the newer events
a client decodes (`user_message`, `prompt`, `prompt_resolved`). The daemon
sends those events only to attachments that name them; an attachment that
names none receives today's `ConfirmRequest` for a prompt and no
`UserMessage` or `PromptResolved`. WHY: an older client fails a whole frame on
an unknown variant, and one stream serves both.

### 8. Each client's part

- **TUI**: lists the project's conversations from the daemon, marking those
  `awaiting you`; resumes, and imports a local-only one once; detaches on
  quit; renders `UserMessage` from other clients; answers prompts as now;
  shows and switches a conversation's unattended mode.
- **`koteli-cli`**: `chat --resume <id>` and a conversation list;
  `ask` keeps `--yes`, and with `--interactive` answers each prompt on the
  terminal, in text for a question; `--unattended wait|automate` sets the
  mode, so a script can start work and leave.
- **GUI**: lists and attaches to conversations; shows each prompt's answers
  and a text box when it accepts text, and the unattended mode.

### 9. Remote-ready, not remote

No new field carries a client's filesystem path for the daemon to open:
attachments travel as content, and `root` stays project-relative. A remote
session would add, on top of this record: a TLS listener opt-in beside the
loopback one; per-client tokens with expiry and revocation, issued by a
pairing command, in place of the one per-start token; a client label from the
token on `UserMessage` and `PromptResolved`; and a cap on attached clients.
None of these is built by I-045.

## Compatibility and migration

- **Wire**: additive. New `RpcMethod`s; optional `events` on attach; new
  `ChatAgentEvent` variants sent only on request; `chat_agent.start` unchanged
  for one migration release. Golden fixtures pin both the old and new forms.
- **Config**: a new `[conversations]` section in `koteli.toml` with
  `unattended` (`wait` or `automate`, default `wait`), `unattended_wait`
  (seconds, default 86,400), and `automate_merge` (`refuse` or `merge`,
  default `refuse`); absent, today's behavior holds except the longer wait.
- **Persisted**: the conversation record is new, with `schema_version: 1` and
  migration tests from its first version on. The TUI's `~/.koteli/session/`
  stays readable and is not rewritten; a conversation is imported from it only
  when resumed.
- **Behavior**: quitting the TUI no longer stops its turns. A migration guide
  in `docs/migrations/` says so, how to stop a turn, and how local sessions
  move to the daemon.

## Consequences

- One copy of each conversation, owned by the process that runs its turns; a
  client that crashes or quits loses nothing.
- The daemon's project directory grows with conversations until they are
  deleted; `conversation.list` reports each one's size.
- A turn the user forgot keeps spending until it ends or is interrupted;
  quitting says so. In `wait` mode a prompt can hold a task slot and its
  workspace transaction for up to `unattended_wait`; in `automate` mode work
  proceeds on decisions nobody reviewed until a client attaches and reads
  them.
- The TUI's user-wide session list becomes per project for conversations held
  by a daemon.

## Alternatives considered

| Option | For | Against |
|---|---|---|
| A. Keep the client-held transcript; only stop cancelling on quit | Smallest change | A second client has no history to show; a client that quits mid-turn never receives the transcript to store; resuming depends on one client's disk |
| B. Store conversations in the daemon, user-wide under `~/.koteli/conversations/` | Matches the TUI's user-wide list | A daemon serves one project and confines tools to it; another project's conversation could not run its tools here |
| C. Store per project (Decision 1) | One owner with the turn, the tasks, and the journal | The TUI list becomes per project |
| D. A new event stream per conversation for prompts and user messages | Old clients never see new events | Two streams to interleave in order, as ADR-0005 Alternative 2 rejected |
| E. Version every frame instead of negotiating events | Uniform | Every client must handle the bump at once; the attach-time list is local and additive |

## Unknowns

- How large conversations grow in practice (tool results are kept whole); the
  record is read and rewritten whole per turn.
- Whether 24 h is the right default wait, and whether `automate` needs more
  rules than the profile's grants and the merge setting (for example a spend
  cap per unattended turn).
- Two people typing into one conversation: refused while a turn runs, but
  nothing orders two sends that race between turns beyond the daemon's
  per-conversation lock.
- The GUI's effort to list, attach, and render prompts (its chat is the least
  complete client).

## Build slices

| Slice | Observable acceptance |
|---|---|
| S2 | `conversation.send` runs a turn on a stored conversation with only its new messages; the record survives a daemon restart and a turn running at the stop is stored `interrupted` with its retry; `chat_agent.start` with `history` imports; `conversation.list`/`get`/`create`/`rename`/`delete` work; old and new forms pinned by fixtures; tests seen failing first; gate passes |
| S3 | In a pty, a TUI that quits mid-turn says the turn keeps running; a new TUI lists the conversation and shows the finished turn; an interrupt still stops a turn; a local-only session imports when resumed; a prompt with no client attached waits past 300 s in `wait` mode and is answered by policy, recorded, in `automate` mode; gate passes |
| S4 | The TUI, `koteli-cli chat --resume`, and the GUI attached to one conversation render the same `UserMessage` and stream; a prompt answered in one is shown answered in the others; gate passes |
| S5 | Every prompt arrives as `Prompt` to clients that ask for it and as `ConfirmRequest` to others; the GUI and `koteli-cli ask --interactive` answer a worker's question in text; gate passes |
| S6 | Live: two clients on one conversation, one quits mid-turn, the other answers a worker's question in text, the task merges; recorded in the conversational agent page |

## Decisions (accepted 2026-11-20)

1. The record as written, with unattended mode ("accept change"): Decisions
   1 to 9.
2. The open questions left at their proposed answers: `unattended_wait`
   defaults to 24 h; `automate` decides by the profile's grants and
   `automate_merge` alone; the conversation list is per project.
3. Approved as additions: the `conversation.*` methods, the `UserMessage`,
   `Prompt`, and `PromptResolved` events, the optional `events` list on
   `chat_session.attach`, the conversation record (`schema_version: 1`), and
   the `[conversations]` keys. The migration guide for quitting no longer
   stopping a turn ships with S3, when that behavior changes.

## Related documents

- [ADR-0005: Daemon-Owned Agent Loop](0005-daemon-owned-agent-loop.md)
- [ADR-0009: Authenticated Daemon Clients](0009-authenticated-daemon-clients.md)
- [ADR-0012: Sessions Own the Orchestration](0012-sessions-own-orchestration.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Architecture](../architecture/architecture.md)
- [Security model](../core/security-model.md)
