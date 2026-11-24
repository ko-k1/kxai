---
title: "ADR-0017: Interrupted Work Resumes on Its Own"
tags: [adr, decision, runtime, lifecycle, recovery, snapshots, suspension]
related: [0014-durable-execution-runtime.md, 0015-daemon-owned-conversations.md, ../core/execution-runtime.md, ../agents/conversational-agent.md]
glossary: [Execution Snapshot, Lifecycle State]
priority: required
reading_order: 17
---

# ADR-0017: Interrupted Work Resumes on Its Own

Status: **Current — accepted decision; every decision built and seen live
on a scratch daemon** as of 2026-11-25 (I-051 S2, S3, S3b).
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

## Rationale

The checkpoint is already the tested resume state; adding a second copy to
the snapshot would let them disagree. Posting the outcome rather than
resuming the turn avoids persisting a turn's partial messages, and the user
keeps control of what the chat does next. A bounded suspension turns the
commonest transient failure into a pause without letting a dead provider
hold work forever.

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

## Verification

Each decision is seen live with the scratch daemon and stub model: a daemon
killed mid-task resumes it at start and the conversation gets the notice
(I-051 S2); a stub answering 503 past the cooldowns suspends the task and
resumes it once it answers (S3).

## Related documents

- [ADR-0014: durable execution runtime](0014-durable-execution-runtime.md)
- [ADR-0015: daemon-owned conversations](0015-daemon-owned-conversations.md)
- [Execution runtime](../core/execution-runtime.md)
- [Plan](../../.agents/plans/2026-11-24-resume-and-suspend.md)
