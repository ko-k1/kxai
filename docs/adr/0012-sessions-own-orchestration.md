---
title: "ADR-0012: Sessions Own the Orchestration; Tasks Come Only from Agents"
tags: [adr, decision, session, task, graph, orchestration, agents]
related: [../operations/node-graph.md, ../core/task-system.md, ../agents/conversational-agent.md, ../agents/interaction-model.md, 0006-chat-delegates-coding-tasks.md]
glossary: [Session, Task, Agent, Node Graph, Orchestration]
priority: required
reading_order: 12
---

# ADR-0012: Sessions Own the Orchestration; Tasks Come Only from Agents

Status: **Accepted decision; Current behavior** as of 2026-10-26. All four
decisions are built. S1: tasks record their session, children and retries
inherit it, and task lists name it and nest children. S2: the TUI and the
dashboard draw a graph per session rooted at its chat agent (interruptible
and askable from the TUI, view-only on the web), and the all-agents view
groups agents under their sessions. S3: every human task-creation path is
removed, with guidance for old callers for one release
([migration guide](../migrations/2026-10-session-owned-tasks.md)). Open:
scripts have no non-interactive way to ask the daemon's chat. The work was
planned in
[`.agents/plans/2026-10-22-session-graph.md`](../../.agents/plans/2026-10-22-session-graph.md)
(S1–S3), and [`dev/gaps.md`](../../dev/gaps.md#sessions-and-task-ownership-adr-0012)
tracks each part until it ships.

**Date:** 2026-10-22

## The user's intent

The decision comes from the project owner, in their words, kept here so the
meaning is not lost in paraphrase:

> graph is orchestration agent visual and control per session, task is in
> session parts unit of working.

> remove chat outside task implementation behavior, and only allow task run
> by agent itself judgement for optimized efficient working.

And, chosen among offered options: the session's chat agent is the root card
of its graph; the global task list and all-agents view stay as an overview.

Read together:

1. A **session** (a chat conversation) is the frame of work.
2. The **graph** belongs to a session. It shows the agents orchestrating that
   session's work, and it is where a human watches and controls them.
3. A **task** is a unit of work inside a session — a part of it, not a
   standalone request.
4. **Only agents create tasks**, by their own judgment of how to split and
   run the work efficiently. A human does not submit tasks; a human talks to
   the session and steers its agents.

## Context

What exists on 2026-10-22, checked in code:

- `Task` and `TaskSummary` carry no session. Chat delegation
  (`run_coding_task`, [ADR-0006](0006-chat-delegates-coding-tasks.md))
  submits a task straight to the runtime; the turn's conversation id never
  reaches it.
- The web and TUI graphs show agents per task or all at once. The chat agent
  is not a node; a graph begins at each task's first agent.
- Humans create tasks through eight paths: the TCP `submit_task` RPC,
  `POST /api/tasks`, the dashboard's `+ New`, the client library,
  `koteli-cli task create` (daemon and self-contained modes), the TUI submit
  form (`n`), and the GUI submit form.
- So one chat request that splits across files shows up as several unrelated
  rows in the task list and as cards with no visible owner.

## Decision

1. **A task belongs to the session whose agent created it.** A task records
   its session (the conversation id); a coordinator's child tasks and a
   retry inherit it.
2. **The graph is per session, rooted at the session's chat agent.** Under
   the root are the tasks it delegated and, below them, their coordinators
   and workers. Steering the root is steering the chat (interrupt the turn,
   send a message); steering a worker stays as it is
   ([node graph](../operations/node-graph.md)). On the web the root card is
   view-only, because chat calls are TCP-only.
3. **Only agents create tasks.** Every human task-creation path is removed.
   Humans keep cancel and retry on tasks agents created.
4. **Global views are an overview.** The task list and the all-agents canvas
   remain for finding and administering anything, and name each task's
   session.

## Consequences

- Removing the human paths breaks a public RPC, an HTTP route, a CLI command,
  and the client library. The [compatibility rule](../../.agents/rules/compatibility.md)
  allows breaks only for listed technical reasons; the owner approved this
  one as an exception. It ships with a migration guide, clear errors for old
  callers for one release, and docs and changelog updates.
- With the offline `mock` provider no task ever starts, since that provider
  never delegates. Task lists and graphs stay empty without a model that
  calls tools.
- Scripts that ran `koteli-cli task create` must ask a chat instead.
- The Windows ConPTY acceptance scenarios that submit through the TUI form
  must delegate through chat.

## Alternatives considered

- **Keep human submission beside agent-created tasks.** Rejected by the
  owner: tasks are parts of a session's work, and splitting work is the
  agents' judgment.
- **Hide the human paths in the UIs but keep the RPC deprecated.** Offered
  and declined: it would leave a way for humans to create tasks.
- **A standalone group for tasks without a session.** Not needed once only
  agents create tasks; every task then has a session.

## Related documents

| Document | Relationship |
|----------|-------------|
| [Node graph](../operations/node-graph.md) | The canvas and agent pane this decision scopes per session |
| [Task system](../core/task-system.md) | Where tasks come from today |
| [Conversational agent](../agents/conversational-agent.md) | Delegation, the only way tasks will be created |
| [Interaction model](../agents/interaction-model.md) | The client surfaces that lose task submission |
| [ADR-0006](0006-chat-delegates-coding-tasks.md) | Chat delegation, which this decision makes the task source |
