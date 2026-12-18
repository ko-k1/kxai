---
title: Task system
tags: [tasks, lifecycle, state-machine, dependencies, validation]
related: [scheduler.md, workflow.md, consistency-model.md, ../quality/failure-mode.md]
glossary: [Task, TaskState, DAG, TaskBudget, Validation Pipeline]
priority: required
reading_order: 4
---

# Task system

Status: **Current — runs only with `[subagents] run_coding_task = true`
(I-098 S5); a daemon without it keeps no tasks and says so** as of 2026-11-12.

This page describes the implemented single-process task lifecycle. Future
distributed scheduling, semantic conflict analysis, and durable runtime state
are not part of the current contract.

## Task contract

`koteli_shared::task::Task` is the serialized task value shared by the runtime
and protocol adapters. Its current fields are:

- a typed `TaskId`, free-form description and `kind`;
- `TaskState`, numeric priority, dependencies, and optional owner;
- scoped context references and tool permissions;
- token, duration, and retry budgets;
- creation time, optional deadline, and optional agent profile;
- runtime-only retry feedback;
- a `brief` ([adaptive orchestration](adaptive-orchestration.md) slice AO1):
  acceptance criteria and constraints from the delegating agent, and a
  `RiskAssessment` (`low`, `elevated`, or `high`, with the factors that set
  it). Coordinator children and retries inherit their task's brief; a task
  serialized without one reads as empty and low risk.

`build_task` assesses risk once, from the writable targets, with
`koteli_core::task_risk::assess`. Security, secret, and key paths and
persisted formats (migrations, schemas, SQL) are high; build, dependency,
and CI configuration and directory or whole-workspace targets are elevated;
anything else is low. File counts are not a factor.

File context references use `ReadOnly` or `ReadWrite` scope. `ToolPermissions`
separately control read, write, and shell execution. Legacy serialized
permissions without a shell field decode with shell execution disabled.

## Authoritative states

The current states are:

```text
Pending -> Queued -> Running -> Passed -> Merged
                         |          \-> Cancelled
                         +-> Failed
                         +-> Retry -> Queued/Running
                         |       \-> RetryExhausted
                         +-> Suspended -> Queued/Running
                         |           \-> Cancelled
                         \-> Cancelled
```

The runtime moves a task `Suspended` when its model provider stays
unavailable and the attempt can continue, then `Queued` again for its next
try ([execution runtime](execution-runtime.md#suspension-on-provider-outages)).

`Failed`, `RetryExhausted`, `Cancelled`, and `Merged` are terminal.
`TaskStateMachine::transition` validates every edge through
`TaskState::can_transition_to`; callers receive a typed `TaskError` for an
invalid edge.

## Submission and dependencies

`RuntimeHandle::submit_task` sends a bounded command to the runtime, which is
the only writer of task and agent registries. A task is rejected unless it is
submitted as `Pending` or `Queued`.

The scheduler validates registration before mutation:

- duplicate task IDs are rejected;
- self and duplicate dependencies are rejected;
- every dependency must already be registered;
- an invalid DAG edge rolls back the new node.

A pending task becomes queued when all dependencies merge. A terminal
dependency failure or cancellation cascades to dependents instead of leaving
them permanently pending. Runtime tests cover release, failure propagation,
invalid graphs, cancellation, and idempotent terminal outcomes.

## Execution and outcomes

The scheduler chooses eligible queued work within the global concurrency
limit. The runtime starts an agent, receives its result over a reliable
bounded outcome channel, applies the state transition, then publishes
observational events.

Agent success enters the workflow/validation boundary. A successful commit
transitions through `Passed` to `Merged`; a workflow or agent failure enters
the retry policy. Broadcast subscribers never drive correctness transitions.

`RuntimeSnapshot` is the read contract for tasks, running agents, mailbox
count, queued count, and running count. Consumers do not receive mutable
runtime maps or locks.

## Budgets

- `max_tokens` is validated for code-worker construction and passed to the
  sampling request/loop limit.
- `max_duration_secs` limits the combined agent and workflow execution.
- `deadline`, when present, further shortens the remaining execution time.
- `max_retries` controls transition to `RetryExhausted`.

Two things outside `TaskBudget` also bound a task. Each attempt's plan
carries a rule-based complexity score that can choose its model
([model router](../operations/model-router.md#what-exists-today)), and a
profile's `budget-usd` caps what a task and its sub-tasks may cost
([configuration](../architecture/configuration.md#agentstoml-and-prompts)).
There is no distributed quota service.

## Who creates tasks

Current ([ADR-0012](../adr/0012-sessions-own-orchestration.md)): only
agents create tasks: a chat turn delegates work (`run_coding_task`), and a
coordinator splits a task into child tasks. No transport, CLI command, or UI
form creates one ([migration guide](../migrations/2026-10-session-owned-tasks.md)).
A task delegated from a chat turn records that conversation as `session`; the
runtime sets a child task's `parent` and gives it the parent's session, and a
retry keeps its task's session. Task lists order children after their parent
and show the session. Humans keep cancel and
retry.

## Persistence and visibility

Task/runtime state is in memory. Daemon TCP/HTTP APIs expose immutable task
summaries and typed task operations. `kotelid` also records each task, so after a
restart unfinished tasks reappear as `Failed` with an `interrupted` attempt
and can be retried, resuming the interrupted worker when its files are
unchanged, and the newest 200 finished tasks reappear with their
checks and timing
([task records](execution-runtime.md#task-records-and-restart)). Plans and
the event journal are not restored. Durable TUI chat sessions are a separate
presentation concern.

## Timing

The runtime records where each task's time goes (`RuntimeSnapshot::timing`),
and decides nothing from it:

- the wait from the task's creation to its first dispatch;
- one record per dispatch (attempt): how long the agent ran, the part of that
  spent waiting for a human (steering, or the worker's `ask_human`
  questions, each recorded with its reply and wait), how long the workflow took (validation, the
  completion gate, the commit), each check with its duration and whether it
  timed out, and how the attempt ended: `committed` (every client shows it
  as `applied to the working tree`, since a merge makes no git commit),
  `retried`, `failed`
  (with its kind: `checks`, `deadline`, `budget`, `agent`, `commit`,
  `interrupted`, `provider`, or `internal`, from the error's type), or
  `cancelled`. `provider` means the model provider was unavailable for now;
  such a task keeps its checkpoint, so a retry resumes it.

`list_tasks` and `get_task` carry it as an optional `timing` field, and
`koteli-cli task status` shows a `Queued` row, one row per attempt, and the
cost when priced (`TaskTiming::rows`); the TUI task detail shows the same
rows (the latest four attempts, earlier ones counted) and the GUI task
detail all of them. An
attempt whose agent was offered `check_change` also says how many checks it
ran and how many passed or found compile errors (`change_checks`), the data
that shows whether checking early saves failed tasks. Each attempt also says
what it spent on models (`usage`): the agent's model, calls, and tool calls;
input tokens (cached and cache-write tokens included), output and reasoning
tokens; the first call's input tokens, about what the harness sends before
any work; and what the policy gateway and the independent review spent. A
failed attempt keeps its usage too. This is the record cost per task is
measured from ([plan](../../.agents/plans/2026-10-30-cost-per-task.md));
with a `[prices]` table in `koteli.toml`
([configuration](../architecture/configuration.md#kotelitoml)) each attempt
also carries its `cost` and the task its total with `prices_as_of`, and
`task status` shows a `Cost` row. A task with sub-tasks also carries
`tree_cost`, its own cost and that of every task under it whose agent
ended, shown as a `Cost with sub-tasks` row. `kotelid` also appends each finished
task's usage to `usage.jsonl`, and `koteli-cli task cost` reports over it
(`task cost <id>` instead shows one task's attempts and cost from the
daemon's record, with a `Cost` row that says when no prices apply):
root tasks (sub-tasks roll up into the task they were split from) and solved
ones, total cost, mean and median cost per task with failures included, cost
and tokens per solved task, unpriced tokens, the cache hit rate, and the
first call's share of all input. `kotelid` keeps a finished task's timing across
restarts; other daemons keep it in memory.

## Verification

Current coverage includes:

- exhaustive allowed/forbidden state-transition tests;
- retry exhaustion and feedback tests;
- dependency release/failure and generated DAG/property tests;
- runtime lag, timeout, deadline, cancellation, and shutdown tests;
- per-attempt timing for committed, retried, failed, cancelled, and
  timed-out attempts, and per-attempt model usage, a failed attempt's and a
  review's included;
- capability-scoped repository and worker-context tests;
- daemon/client task-operation compatibility tests.

See [Scheduler](scheduler.md), [Repository Model](repository-model.md), and
[Testing Strategy](../quality/testing-strategy.md).

## Related documents

- [Scheduler](scheduler.md)
- [Workflow](workflow.md)
- [Consistency model](consistency-model.md)
- [Failure Mode Catalog](../quality/failure-mode.md)
