---
title: "ADR-0017: Interrupted Work Resumes on Its Own"
tags: [adr, decision, runtime, lifecycle, recovery, snapshots, suspension]
related: [0014-durable-execution-runtime.md, 0015-daemon-owned-conversations.md, ../core/execution-runtime.md, ../agents/conversational-agent.md]
glossary: [Execution Snapshot, Lifecycle State]
priority: required
reading_order: 17
---

# ADR-0017: Interrupted Work Resumes on Its Own

Status: **Current — accepted decision; Decisions 1 to 5 built and seen live
on a scratch daemon (I-051 S2, S3, S3b); Decisions 6 to 9 built (I-092 S2,
S3, S3b) and seen live on LM Studio and Kilo nemotron (I-092 S4)** as of
2026-12-10. Since I-098 S4 a default chat turn writes in place
([ADR-0025](0025-commands-and-writes-in-the-project.md) Decision 4), so
Decisions 6 and 7 have no commit step there, and a killed daemon's turn
keeps its writes, `/undo` after the restart taking them back; under
`[subagents] run_coding_task = true` turns commit as these Decisions say.
Amended 2026-12-10 (I-092 S3b, the user's D37): a silent link is noticed
by heartbeats on the attach stream (Decision 9).
Amended 2026-12-10 (I-092 S1, the user's D33–D36): a chat turn stopped
before it ends keeps its work, a daemon asked to stop commits its running
turns, a cut model stream is retried, and a CLI client whose link to the
daemon drops reconnects (Decisions 6 to 9). Decision 6 reverses the first
alternative below, which the user had declined: a stopped turn's completed
tool calls are now kept in the conversation.
Amended 2026-11-25 (I-051 S3b): the human answers at the conversation's
next turn, prompted by a notice, within 30 minutes; and a task with no
conversation is refused, as before, since no `task approve` command exists
(Decision 3's last sentence named one in error).
Amended 2026-11-25 (I-051 S3): suspension is the task state `Suspended`,
not the agent lifecycle states; each try runs a new agent that continues
from the checkpoint, and a suspended attempt is recorded `failed (provider)`
so older daemons read its record.
Amended 2026-11-24 (I-051 S2): a notice is an ordinary stored message (a
user message of untrusted data with source `task_notice`), so the
conversation record gains no message kind and older daemons read it; the
retry's `resumes` field is ignored by older daemons, which do not refuse
unknown task fields. Neither change needs a migration guide.

**Date:** 2026-11-24

## Context

A code worker already checkpoints its conversation, edits, and budget after
every completed model turn, and `task retry` resumes from that checkpoint
when the files it edited are unchanged
([execution runtime](../core/execution-runtime.md#resuming-an-interrupted-worker)).
But a `kotelid` restart still ends every unfinished task `Failed
(interrupted)`, because no chat turn waits for it and its human gate would
have no one to ask. Execution snapshots are saved on every lifecycle move
and deleted at the next start without being read, and the `suspended` and
`resuming` states are unused. A provider outage that outlasts three
cooldowns fails the task. Since [ADR-0015](0015-daemon-owned-conversations.md)
the daemon owns conversations, so a result and a question now have a place
to go after a restart.

## Decision

1. **Snapshots index what to resume; checkpoints hold the state.** At start,
   each snapshot a stop or crash left names an agent that was running. The
   runtime moves it `resuming`, then `running` from its task's checkpoint
   when it is a code worker whose edited files still hash as recorded, or
   `failed` with the reason otherwise. The snapshot keeps references only
   (ADR-0014), and its format does not change. Tasks that do not resume end
   `Failed (interrupted)` as today.
2. **The outcome goes to the conversation that delegated.** The interrupted
   turn stays `interrupted`. When a resumed task ends, the daemon appends a
   `notice` message to that conversation (task, outcome, files); following
   clients see it live, and the next turn's model reads it as data. The
   conversation record gains the `notice` message kind; a daemon older than
   it refuses such a record, as with earlier record fields.
3. **A human gate after a restart is a typed prompt in that conversation**,
   answered in any client or by its unattended policy. A task with no
   conversation waits for `task approve`.
4. **Provider outages suspend.** Past the three cooldowns the task moves
   `suspended`; the daemon probes the provider every 60 s and moves it
   `resuming`, then `running` from its checkpoint, when a probe answers, for
   at most 30 minutes, then fails as today. A human pause also shows as
   `suspended`.
5. **No restart loop**: at most one automatic resume per task per daemon
   start, and none for a resume that was itself interrupted.
6. **A chat turn stopped before it ends keeps its work** (D33). A turn the
   user interrupts (Alt+i, Ctrl+C, `ask --timeout`), one whose provider is
   still down after the cooldowns, and one that fails after it wrote commit
   their staged writes, as a turn at the turn limit does (I-087 S5), and
   keep their messages up to the last completed tool batch, so "go on"
   continues from what is on disk. The answer names the stop and says the
   user can go on; `/undo` reverts the turn as one. A turn stopped before
   any write leaves the tree as it was.
7. **A daemon asked to stop commits its running turns** (D34). On SIGTERM,
   Ctrl+C on `kotelid`, or a service stop, each running turn is stopped and
   committed as Decision 6 says before the daemon exits, within 10 s; the
   conversation is listed `interrupted`, and "go on" after the next start
   continues it. A kill or crash (SIGKILL, power) still loses the running
   turn's staged writes.
8. **A model stream cut mid-answer is retried** (D35): the partial answer is
   discarded and the call made again, as a failed attempt is
   (`retrying complete provider attempt`), within the turn's cooldowns.
   Seen live in I-092 S1 with nothing built: a proxy cutting koteli's first
   streamed response after 2 KiB, the turn went on and passed.
9. **A CLI client whose link to the daemon drops reconnects** (D36):
   `koteli-cli ask` and `chat --resume` reconnect for up to 60 s, printing
   one line, and follow the turn to its end, as the TUI reconnects each
   second; past that they exit as when the daemon is unreachable. A link
   that goes silent without closing, as a dropped network can leave one and
   as S1's forwarder did, is noticed by heartbeats (D37): a daemon lists
   `heartbeats` in its status features and sends `{"request_id": …,
   "heartbeat": 15}` every 15 s on an attach that asks for the `heartbeat`
   event; a client that hears nothing for 45 s takes the link as dropped.
   Additive: an older client never asks, an older daemon never lists it.
   Built in I-092 S3 (a link that errors or closes) and S3b (a silent one).

## Rationale

The checkpoint is already the tested resume state; adding a second copy to
the snapshot would let them disagree. Posting the outcome rather than
resuming the turn avoids persisting a turn's partial messages, and the user
keeps control of what the chat does next. A bounded suspension turns the
commonest transient failure into a pause without letting a dead provider
hold work forever.

Decisions 6 to 9 come from I-092 S1, where the parity runner stopped runs
mid-turn on six harnesses on one model
([parity baseline](../quality/parity-baseline.md#interruptions-2026-12-10)).
Every reference harness writes each edit as it makes it and kept 2 to 4
files at the stop, then finished after "go on"; koteli, staging a turn's
writes until it ends, kept none, and dropped the stopped turn from the
conversation, the user's request included, so "go on" found nothing to
continue. Committing at the stop keeps koteli's single commit per turn,
its undo, and its transactional shell, where writing each edit through
would give them up. Through a cut link, `ask` stopped printing and waited
until its timeout while the daemon finished the turn, then reported it
cancelled.

## Consequences

- A restart finishes most delegated work without the user's action.
- Conversations carry notices; clients render a new message kind.
- An older daemon cannot open a conversation that holds a notice; the
  migration note says so.
- `suspended` and `resuming` appear in lifecycle events and clients.

## Alternatives considered

- **Resume the interrupted turn too**: the chat model would get the task as
  its tool result, but the record would have to keep a turn's partial
  messages; declined by the user for now.
- **Keep `task retry` manual**: leaves every restart to the user.
- **Copy the conversation into the snapshot**: duplicates the checkpoint.
- **No runtime suspension**: an outage longer than 150 s keeps failing work
  the provider could finish minutes later.
- **Write each edit through to the working tree** (I-092), as the reference
  harnesses do: gives up the turn's single commit and its transactional
  shell, a security boundary.
- **Journal each tool batch's staged writes** (I-092), so the next start
  offers them after a kill or crash: deferred by the user (D34).
- **TCP keepalive for a silent link** (I-092), short timings through the
  `socket2` crate: a new dependency, and a stuck daemon still answers
  keepalive probes; the user chose the heartbeat (D37).

## Verification

Each decision is seen live with the scratch daemon and stub model: a daemon
killed mid-task resumes it at start and the conversation gets the notice
(I-051 S2); a stub answering 503 past the cooldowns suspends the task and
resumes it once it answers (S3). Decision 8: the parity runner's proxy
cut a model stream mid-answer and the turn passed (I-092 S1). Decision 6:
linked tests on the fixture model, a turn stopped after a write keeping it on
disk and in the conversation, `/undo` taking it back, a failed one keeping
it, and one stopped before any write changing nothing (I-092 S2). Decision
7: a daemon sent `SIGTERM` mid-turn keeps the write and lists the turn
`interrupted`, "go on" after the restart continuing it, while one killed
keeps nothing (S3). Decision 9: `ask` and `chat --resume` through a remote
whose link a forwarder closes mid-turn reconnect, say so once, and print
the turn's answer (S3); through one gone silent, `ask` notices within 45 s
and reconnects, and a turn quiet for 50 s on a live link is left alone
(S3b). Live (S4, [parity baseline](../quality/parity-baseline.md#interruptions-live-2026-12-10)):
P20 and P21 pass on both models, each stop keeping the files written; the
link-cut check reconnects through a silent link and a closing one.

## Related documents

- [ADR-0014: durable execution runtime](0014-durable-execution-runtime.md)
- [ADR-0015: daemon-owned conversations](0015-daemon-owned-conversations.md)
- [Execution runtime](../core/execution-runtime.md)
- [Plan](../../.agents/plans/2026-11-24-resume-and-suspend.md)
- [I-092 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-092-interruptions-do-not-lose-a-session)
