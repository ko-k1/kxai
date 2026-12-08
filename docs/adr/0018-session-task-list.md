---
title: "ADR-0018: The Session's Task List"
tags: [adr, decision, sessions, tasks, conversation, work-list, evidence]
related: [0012-sessions-own-orchestration.md, 0015-daemon-owned-conversations.md, ../agents/conversational-agent.md, ../semantic/evidence-graph.md, ../quality/parity-baseline.md]
glossary: [Session Task List]
priority: recommended
reading_order: 18
---

# ADR-0018: The Session's Task List

Status: **Future — accepted decision; nothing is built, the build deferred by
the user** as of 2026-12-08. D14–D17 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-08. At the I-090 S1 checkpoint the user
deferred the build (S2–S4), as no run of the
[parity baseline](../quality/parity-baseline.md#p13-and-p14-2026-12-08)'s P13
and P14 called a list tool.

**Date:** 2026-12-08

## Context

The user asked that a task be "what other harnesses call a goal, done
better: the work broken down into a simple list that humans and models
both manage, several per session". Today a task is a delegated worker job:
a record the runtime keeps for one `run_coding_task` call, which only
agents create ([ADR-0012](0012-sessions-own-orchestration.md)). A session
has no list that its root and its user keep together. The conversation
ledger (I-069) lists what a session delegated, derived each turn from
those records, and a session's chat turns now make most changes themselves
(I-087), so the ledger is usually empty.

The reference harnesses each give the model a list, from their installed
files (2026-12-08):

| Harness | The list |
|---|---|
| opencode, Kilo | `todowrite`: the whole list on each call, each item with a state; kept per session |
| Claude Code | `TaskCreate`, `TaskUpdate` (state, owner, blocks and blocked-by), `TaskList`, `TaskGet`; kept on disk and shared between sessions by a list id |
| Codex | `update_plan` (steps, each with a state), and one **goal** per thread: an objective with a token budget, set and paused by the user, continued while the thread is idle, marked complete after the model audits itself |
| pi | none built in; an example extension keeps a list in its tool results |

Measured: in the I-089 baseline's 60 reference runs on one model, no
harness called its list tool, every scenario being one request or two
turns. S1 adds P13 (six asks in one message) and P14 (four changes
planned, one dropped and one added by talking, then made) to measure the
need where a list is meant to help; their results are in the
[parity baseline](../quality/parity-baseline.md).

## Decision

1. **A session keeps a task list.** Each task has an id koteli assigns
   (`t1`, `t2`, …, never reused in the session), a title, and a state:
   `pending`, `in_progress`, `done`, or `dropped`. Its record keeps each
   state change with the turn that made it. A session holds at most 50
   tasks that are not `done` or `dropped`.
2. **The root writes it with one tool** (D15), `update_tasks`, which takes
   the whole list on each call: an item with an id updates that task, an
   item without one is a new task, and a task left out is recorded
   `dropped`, kept in the record, and listed again if a later call sends
   its id. A call naming an id koteli did not assign, or going past the
   cap, is refused with the reason and changes nothing. The tool is
   offered on turns whose profile may write (auto and `build`); its
   description says to use it for work of three steps or more, or when
   the user asks for a plan or a list.
3. **It is kept in the session's record** (D16), the daemon's
   `sessions/<id>.json` ([ADR-0015](0015-daemon-owned-conversations.md)),
   as an optional `tasks` field, with `schema_version` raised from 2 to 3.
   A version-2 record opens with an empty list and is backed up before its
   first rewrite, as version 1 was; a daemon that reads up to version 2
   refuses a version-3 record with its existing "upgrade koteli to open
   it", rather than reading it and dropping the list at its next write.
4. **Every turn is given the list**, beside the conversation ledger in the
   compiled `chat_context` block that each of the turn's model calls
   carries and the transcript never stores
   ([conversational agent](../agents/conversational-agent.md)): open tasks
   first, then done and dropped ones, the oldest of those cut first under
   the block's budget. A compaction, a resume, or a daemon restart
   therefore keeps it.
5. **Done is evidenced by koteli, not claimed.** Each file a turn commits
   while a task is `in_progress` is credited to that task. When the task
   becomes `done`, its record keeps those files and the last check that
   ran on them after their last change, as the
   [evidence store](../semantic/evidence-graph.md) holds it for chat turns
   (I-081), with its result; a task done with no file or no such check
   reads `unchecked`. No model is asked whether the work is done.
6. **Clients show it; only the root edits it.** The list reaches every
   client following the session as an additive event, which an older
   client skips as it skips any event variant it does not know. `ask`
   prints it after the answer and in `--output json` as `tasks`;
   `koteli-cli chat` prints it when it changes; the TUI's `/tasks` shows it
   above the session's background jobs; the GUI's sidebar shows it. The
   user steers it by talking ("drop the second", "do the third first",
   "what's left?"); no form or command edits it, as ADR-0012 has only
   agents create tasks.
7. **Its items are tasks** (D14). New user-facing text calls a delegated
   record a **job**. `koteli-cli task`, the protocol's `Task*` names, and
   the task records keep their names until I-091 links a job to the task
   it carries out and renames them with a migration guide.
8. **A turn ends when its work does** (D17). A turn that ends with tasks
   still `pending` ends; the list shows what is left, and "go on"
   continues it. Nothing continues a session without a user message.

## Rationale

- One tool taking the whole list is the shape opencode, Kilo, and Codex
  use, and one call shape suits the 2-bit local model koteli is measured
  on; comparing each list with the last gives koteli every state change
  without asking the model for one.
- The list belongs to the session the user opens and resumes, so it is
  kept where the session is, through restarts and resumes, and given to
  every turn so a compaction cannot drop it.
- koteli already records which files a turn committed and which checks
  ran on them; reading those records makes done a fact of the run.
  Codex's goal asks the model to audit itself instead.
- A refused newer record is a visible downgrade problem; a dropped list is
  a silent one.

## Consequences

- A new tool sits on the root's path, and a small model may write a list
  for a one-step request, costing time and tokens where the baseline's
  five reference harnesses wrote none. I-090 S4 reruns P1–P12 on koteli to
  see the cost.
- A model that sends only the task it changed drops the others. They stay
  in the record as `dropped`, shown to the model and the user, and come
  back when a later call sends them; S4 watches for it on real models.
- Until I-091, "task" names both the list's items and `koteli-cli task`'s
  records.
- A session a version-3 daemon wrote cannot be opened by an older one.

## Alternatives considered

- **Claude Code's per-item tools** (create, update, list, get): smaller
  calls and no list to resend, but four tools for the model to choose
  between.
- **A plan** (`/plan`, Codex's `update_plan`): no collision with today's
  task, but not the user's word, and a plan is a list of steps, not of
  work that outlives a turn.
- **Keeping `schema_version` 2**: readable both ways, but an older daemon
  that rewrites a session loses its list without a word.
- **Continuing pending tasks unattended**, as Codex continues a goal:
  spends tokens no one asked for, for a need no run has shown.
- **A project-wide file of tasks** beside `tasks/`: outlives the session
  that made it, which the user did not ask for, and needs its own
  ownership rules.

## Verification

The [I-090 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-090-tasks-are-the-sessions-work-list)
holds each slice's acceptance: S2 the record, the tool, and the list in
every turn after a restart and a compaction; S3 the evidence of done and
the clients; S4 the live runs on both models, with P1–P12 rerun.

## Related documents

- [ADR-0012: Sessions Own the Orchestration; Tasks Come Only from Agents](0012-sessions-own-orchestration.md)
- [ADR-0015: The Daemon Owns Conversations, and Every Client Can Share One](0015-daemon-owned-conversations.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Evidence Graph](../semantic/evidence-graph.md)
- [Parity baseline](../quality/parity-baseline.md)
