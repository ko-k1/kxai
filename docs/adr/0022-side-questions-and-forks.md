---
title: "ADR-0022: Side Questions and Forks"
tags: [adr, decision, sessions, side-question, fork, commands, protocol]
related: [0015-daemon-owned-conversations.md, ../agents/conversational-agent.md, ../agents/interaction-model.md, ../quality/parity-baseline.md]
glossary: [Side Question, Fork]
priority: recommended
reading_order: 22
---

# ADR-0022: Side Questions and Forks

Status: **Current — accepted decision; built: the fork, `session.fork` and
`/fork` in the TUI and `koteli-cli chat` (I-094 S2,
[forks](../agents/conversational-agent.md#forks)), and the side question,
`session.side_question` and `/btw` in both (I-094 S3,
[side questions](../agents/conversational-agent.md#side-questions)); seen live
on both models, P23 and P24 passing
([parity baseline](../quality/parity-baseline.md#side-questions-and-forks-live-2026-12-11), S4)**
as of 2026-12-11. D38–D42 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-11, and at S1's checkpoint the user
chose to build S2 as designed ("continue"). Built as decided, with these
placements: `forked_from` is kept in the record only, not in a session's
summary, so no client type changed; a fork its client gives no title is
named after its source, marked `(fork)`; a side question's tool traffic goes
as bracketed text, as a request that offers no tools cannot carry tool calls
on every provider; its answer streams as `ChatCompletionDelta` frames, the
shape a streamed completion already has; and the in-process `koteli-cli
chat` takes `/btw` between turns only, its input box being closed while a
turn runs (the TUI and `chat --resume` take it mid-turn). The GUI and the web
dashboard have neither command.

**Date:** 2026-12-11

## Context

The user's addendum to the reset asks for `/fork <prompt>` and
`/btw <prompt>`. koteli has neither: the TUI answers `/btw` with a hint to
open a tab with `/new`, and nothing copies a session, `session.create`
taking only a title and the unattended mode
([I-094 evidence](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-094-btw-and-fork)).

The reference harnesses, read from their installed files: all five fork a
session into a new one that carries its history, from their command lines
too (Claude Code `--resume --fork-session` and `/fork <directive>`, Codex
`/fork` and `exec fork`, opencode and Kilo `run --fork`, pi `/fork`,
`/clone`, and `--fork`). Two have a side question, only in their TUIs:
Claude Code's `/btw`, a separate call that shares the conversation while
the main turn runs, with no tools, whose answer is never added to the
conversation; and Codex's `/side` (alias `/btw`), a temporary side chat on
a fork of the thread, with the thread's tools under a rule to change
nothing unless asked, not saved.

I-094 S1 measured the fork ([parity baseline](../quality/parity-baseline.md#forks-2026-12-11)).
In P23 the user names two flags and their output (`crest 21.5C`,
`trough 20.0C`) and asks for no change yet; a fork of that session is asked
for the first flag, and the first session, afterwards, for the second.
Claude Code, Codex, opencode, pi, and Kilo passed, each fork by its own
command carrying the conversation and writing only the first flag, and each
first session going on with its own. koteli read FAIL in 3 of 3 runs, two on
LM Studio and one on Kilo: with no fork, its second turn ran in a new
session that said "No prior context exists in this workspace" and printed
`max 21.5C over 2 readings`. The side question was not measured: no
reference harness's can be driven from its command line, so P24 is judged
on koteli from S3 on.

Two facts of koteli's own shape the decision rests on. A session's record
(`sessions/<id>.json`) holds its whole conversation and its settings, and
one turn runs at a time per session but any number across sessions
([ADR-0015](0015-daemon-owned-conversations.md)), so a copy is a new record
whose turns can run beside its source's. And a running turn's messages
live in its own loop until it ends: the record holds the conversation
before it and the running request, so nothing outside the turn sees the
tool batches it has completed.

## Decision

1. **What a side question sees** (D38): the session's conversation and,
   while a turn runs, that turn's request and the tool batches it has
   completed, which the turn shares after each batch; then the earlier
   questions and answers of the same side panel; then the question. So
   "which files have you changed?" asked mid-turn is answered from the work
   so far.
2. **What a side question may do, and what is kept** (D39): it is one
   model call on the session's model with no tools. None is offered, the
   request says so, and a tool call the model writes is shown as text and
   never run. Its answer goes to the asking client only. Nothing is stored:
   not in the session's record, not in a later turn's request, not in a
   compaction, not in what another attached client sees; the asking client
   shows it apart from the transcript and drops it when closed. It runs
   beside a running turn and never stops it.
3. **What a fork copies** (D40): `/fork <prompt>` copies the session as
   stored (while a turn runs, the conversation before it, said in one
   line) into a new session: its conversation, model, profile, and
   reasoning effort. "Allow for this session", the unattended mode, and
   the undo marks are not copied, so the fork asks again and undoes only
   its own turns. The new record notes `forked_from`, the source's id and
   the number of messages copied, an optional field with no schema bump.
   The prompt then runs as the fork's first turn; the source is left as it
   was, its running turn going on. Both work on the one working tree.
   `/fork` with no prompt makes the copy and waits for the user's message.
4. **Where the user lands** (D41): the TUI opens the fork in a new tab and
   focuses it, its turn running, the source's tab going on behind it;
   `koteli-cli chat` continues in the fork and prints one line naming the
   session it left (with `--resume`, kept by the daemon; in-process, until
   the chat exits).
5. **The wire** (D42): two methods, each listed in
   `daemon_status.features` and used by a client only when listed.
   `session.fork { session_id, title? }` (`session_fork`) answers the new
   session's summary; the client then sends the prompt with `session.send`.
   `session.side_question { session_id, question, history? }`
   (`side_questions`) streams the answer as text deltas on its own request
   and ends with the whole answer; closing the request stops it. A daemon
   that lists neither answers `/fork` and `/btw` in the client with one
   line saying it is too old.

## Rationale

- A fork is the reference harnesses' common operation, and in koteli it is
  a record copy: the daemon already keeps the whole conversation, and a
  new session's turn already runs beside another's.
- A side question with no tools, as Claude Code's, needs no confirmation
  and no second agent loop, and cannot change the project, so its answer
  can be dropped without undoing anything.
- Sharing the running turn's completed batches is what makes a side
  question mid-turn useful; the record alone would answer from before the
  turn began.
- Not copying "allow for this session" keeps a grant to the session the
  user gave it in; a fork's first destructive call is asked again.
- Two calls for a fork (copy, then send) reuse `session.send`, its
  idempotency key, and its attach, rather than a second way to start a
  turn.

## Consequences

- Two additive methods, two feature entries, and one optional record
  field; an older daemon drops `forked_from` on its next write, losing only
  the link.
- A fork and its source can change the same file at once, as two tabs can
  today: each turn's writes commit when it ends, and an undo refuses a file
  changed since.
- The running turn copies its messages after each tool batch so a side
  question can read them (decision 1); I-094 S4 reruns P1–P10 to see that
  it costs nothing measurable.
- `/btw` stops being a migration hint; `/fork` is a new command in the TUI
  and `koteli-cli chat`. The GUI and the web dashboard get neither in
  I-094.

## Alternatives considered

- **A side question that sees the stored conversation only** (D38's
  alternative): simpler, but asked mid-turn it answers from before the
  turn.
- **Codex's `/side`** (D39's alternative): a temporary side chat with the
  session's tools under a no-changes rule; it can look things up, but
  brings confirmations, a second agent loop, and a rule the model may not
  keep.
- **Forking from an earlier message** (D40's alternative), as pi's `/fork`,
  opencode's fork before a message, and Claude Code's `/branch`: deferred,
  as `/undo` already goes back.
- **The fork in the background** (D41's alternative), as Claude Code's
  `/fork`: the user stays, told how to open it; a tab is koteli's way to
  hold a second session in view.
- **A side answer returned whole** (D42's alternative): simpler, but a slow
  local model shows nothing until it ends.

## Verification

The [I-094 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-094-btw-and-fork) holds each slice's acceptance:
S2 the fork on the fixture model and `/fork` in both clients; S3 the side
question, mid-turn included, and `/btw`; S4 P23 and P24 on both models,
with P1–P10 rerun; S5 the review.

## Related documents

- [ADR-0015: Daemon-Owned Conversations](0015-daemon-owned-conversations.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Interaction Model](../agents/interaction-model.md)
- [Parity baseline](../quality/parity-baseline.md)
