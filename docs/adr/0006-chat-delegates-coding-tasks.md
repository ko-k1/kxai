---
title: "ADR-0006: Chat Turns Delegate Coding Tasks"
tags: [adr, decision, conversational-agent, daemon, task-pipeline, delegation]
related: [0005-daemon-owned-agent-loop.md, 0004-conversational-agent.md, ../agents/conversational-agent.md, ../core/workflow.md]
glossary: [run_coding_task]
priority: required
reading_order: 6
---

# ADR-0006: Chat Turns Delegate Coding Tasks

Status: **Current — accepted decision** as of 2026-09-22.

> Amended the same day, after acceptance: see
> [Amendment (2026-09-22)](#amendment-2026-09-22). The accepted text below is
> unchanged; where the amendment disagrees with it, the amendment is current.

**Date:** 2026-09-22

Builds on [ADR-0005](0005-daemon-owned-agent-loop.md), whose amendment removed
the client-side `run_agent_task`, and keeps [ADR-0004](0004-conversational-agent.md)'s
rule that coding work stays on the task pipeline.

## Context

Since ADR-0005 a chat turn runs in the daemon, beside the task runtime. The
old delegation tool submitted child tasks over a client connection and was
removed with the client-side loop, so a chat agent could no longer hand work
to the pipeline that validates and commits code (roadmap item 1.3; the
`run_coding_task` that T-023 deferred). Turn and task now share a process, so
delegation needs no connection. Three existing properties shape the design:

- A turn's writes stay in a private overlay until the turn commits, while a
  task commits its own change straight to the project files.
- A task's outcome is reliable only in the runtime snapshot; the event bus is
  observational and bounded. `CoordinatorAgent` reads its children the same
  way.
- The default task budget (4 000 tokens, 120 s) caps the worker's whole tool
  loop and fits the offline provider, not a real one.

## Decision

The daemon offers chat turns that may write and execute `run_coding_task {
description, targets, kind? }`, which submits one task through the
in-process runtime and returns its outcome as the tool result.

1. **Offered only where it can work, and only as execution.** A turn must be
   granted both `write` and `bash`, run on a daemon whose task repository is
   the project (not `repository_mode = "memory"`), and be rooted inside that
   repository; otherwise the tool is absent. Validation builds the delegated
   change and runs the project's tests — code the task's agent wrote — so
   delegating is executing, and takes the grant the shell takes. A
   profile-less turn, which never shells out, cannot reach execution through
   the pipeline instead. The tool is destructive, so the normal confirmation
   applies.
2. **Targets are the turn's paths.** One to eight targets relative to the
   turn root: a trailing `/` or an existing directory grants a directory, `.`
   the whole root. They are validated as workspace paths and mapped into the
   task repository. Several targets split into one sub-task each, as any task
   does.
3. **Collisions are refused up front.** A target covering a path the turn has
   already staged is refused before anything is submitted: the task would
   start from the committed file and commit over it, and the turn's own commit
   would then fail on that path and roll the whole turn back. A turn starts at
   most eight delegations.
4. **The task runs on the turn's model.** It names the turn's profile and gets
   a delegation budget of 200 000 tokens and 600 s. Worker tools come from the
   task, never the profile, so it gets no shell.
5. **The snapshot decides; the journal reports.** The call polls the runtime
   snapshot until the task is terminal and cancels it 30 s past its budget.
   The report — sub-task states, failure reasons, usage, and the agent's own
   summary labelled as model output — is read afterwards from the retained
   journal. The runtime publishes a terminal event before any later snapshot
   can show that state, so the report sees it. Sub-tasks are found by owner:
   the agents polling saw, plus the dispatch records the journal keeps.
6. **Interrupting the turn cancels the task.** The call holds a guard that
   cancels the task if the call is dropped mid-wait, which is what aborting
   the turn does.
7. **A landed delegation pins the turn.** The task commits outside the turn's
   transaction, so a failed turn whose delegated work may have merged is not
   retryable.

## Rationale

- **One implementation for every client.** The CLI, the TUI, and any later
  GUI chat reach it through the daemon turn.
- **No new power for an unauthenticated caller.** Any local process can
  already submit the same task directly. Amended 2026-09-24: callers must
  now authenticate ([ADR-0009](0009-authenticated-daemon-clients.md)), so
  this holds for any authenticated client.
- **No wire change.** The outcome is an ordinary tool result.
- **Correctness rides the reliable outcome**, not a subscription that can lag
  or report a gap.

## Consequences

- The turn waits for its task. The TUI shows the running heading with its
  elapsed time, and the task's progress in its task and graph views;
  streaming that progress into the chat is Future.
- A delegated change is committed when its task merges, whatever happens to
  the turn afterwards: rolling the turn back does not undo it.
- The turn's repository and the task pipeline's are separate
  `FilesystemRepository` instances over one `.koteli/store`, and each keeps
  the commit log it loaded. A turn that commits after a delegated task
  therefore records a parent that predates the task's commit. Files are
  unaffected and nothing walks the parent chain yet; a future `/undo` must.
  *2026-10-22:* `/undo` does not walk it: it applies each turn's own inverse
  changes, guarded by content hashes, and leaves a delegated change in
  place, reporting it.
- A very long task can outlive the journal's retention for its earliest
  records; the report then omits what was lost, never the outcome.

## Alternatives considered

### 1. Keep delegation client-side

Rejected with ADR-0005: the client would have to stay connected for the whole
task, and the daemon already owns the runtime.

### 2. A child agent turn instead of a task

A sub-conversation with its own tools would cover non-code work, but it gives
up the task pipeline's validation and scoped commit. Future.

### 3. Commit the turn's overlay before delegating

Removes the collision rule but breaks the turn's atomicity: a later failure
could not roll back what was committed first.

### 4. Follow the task through an event subscription

Lower latency, but the bus is observational and can gap. The snapshot carries
the reliable outcome, and the journal suffices for the report.

## Verification

- `crates/application/src/chat_tools/coding_task.rs` — arguments and targets
  accepted and refused identically on every platform.
- `crates/application/src/daemon/chat/coding_task/tests.rs` — a merged task's
  report; a failed task's reason; a split task naming its merged sub-tasks;
  staged targets, malformed arguments, and the per-turn cap refused before
  submission; a refused submission freeing its slot; an interrupted call
  cancelling its task; a deadline cancelling and reporting; targets mapped
  into the repository with the turn's profile and budget; the offer rule,
  including a write-only and an execute-only turn refused; and a two-target
  task run through a real runtime to a merge.
- `crates/application/src/daemon/chat/agent.rs` — a failed turn whose
  delegation landed is not retryable.
- `crates/application/src/daemon/chat.rs` — only a daemon committing to the
  project offers delegation.
- `crates/infrastructure/tests/workspace_transaction.rs` — staged paths, and a
  commit underneath an unstaged file reaching the turn and its commit.

## Amendment (2026-09-22)

Recorded after acceptance, when review found two gaps in the accepted design.
Each item states what it changes.

1. **A target reaches every path under its name** (sharpens Decision 3). A
   staged path collides with a target when it is the target or lies under it,
   compared by path component, whatever form the target takes. A bare name
   can mean a directory that exists only in the turn's overlay, which the disk
   check that adds its `/` cannot see; the task could then create a file of
   that name and block the turn's commit of the files beneath it.
2. **A call that loses sight of its task cancels it** (extends Decision 6).
   When the runtime can no longer be read, the call reports the task as not
   followed and its guard cancels the task, as for an interrupted turn,
   instead of leaving it to run unobserved.

Verification added for the amendment:

- `crates/application/src/daemon/chat/coding_task/tests.rs` — a bare name over
  a directory only the turn created is refused while a name sharing its
  prefix is not, and losing sight of a task cancels it.

## Related documents

- [ADR-0005: Daemon-Owned Agent Loop](0005-daemon-owned-agent-loop.md)
- [ADR-0004: Conversational Agent with Tool-Use](0004-conversational-agent.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Workflow](../core/workflow.md)
