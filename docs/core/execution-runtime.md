---
title: Execution Runtime
tags: [runtime, lifecycle, persistence, recovery, snapshots]
related: [../adr/0014-durable-execution-runtime.md, scheduler.md, task-system.md, event-system.md, adaptive-orchestration.md, ../agents/agent-model.md]
glossary: [Execution Slice, Execution Snapshot, Lifecycle State]
priority: required
reading_order: 14
---

# Execution Runtime

Status: **Partial — built only with `[subagents] run_coding_task = true` (I-098 S5)** as of 2026-12-14. The runtime drives each agent's
lifecycle (`created`, `ready`, `running`, `waiting` on its children, then
`completed`, `failed`, or `cancelled`), publishes every move, and the daemon
saves a snapshot per move while the agent runs. A restart reports each
unfinished task as failed, interrupted (S7a); retrying one resumes its code
worker from its last completed model turn when the files it edited are
unchanged (S7b), and since I-051 S2 the daemon does that retry itself at
start for each task a stopped daemon left running and tells the delegating
conversation how it ended ([resuming at start](#resuming-at-start)). Since
I-051 S3 a task whose provider stays unavailable is suspended and tried
again instead of failing ([suspension](#suspension-on-provider-outages)).
The runtime also
records where each task's time goes (S1), holds back tasks whose writes
overlap a running one, and keeps a human's gate answer off the deadline
(S2a). The agent lifecycle states `suspended` and `resuming` are not used:
suspension is a task state, and each try runs a new agent.

Decided by [ADR-0014](../adr/0014-durable-execution-runtime.md); resuming at
start and suspension on provider outages by
[ADR-0017](../adr/0017-interrupted-work-resumes.md).

## Goal

Agents should not stay resident while they wait. The runtime persists an
agent's execution state, releases its worker, and resumes it when an event it
waits for arrives, including after the daemon restarts.

## Lifecycle

`koteli_core::execution::LifecycleState` has ten states. `check_transition`
accepts these moves and refuses every other:

| From | To | Cause |
|---|---|---|
| `created` | `ready` | execution |
| `ready` | `running`, `cancelled` | execution |
| `running` | `completed`, `failed`, `waiting`, `cancelled` | execution |
| `waiting` | `running`, `suspended`, `cancelled` | execution |
| `suspended` | `resuming`, `cancelled` | execution |
| `resuming` | `ready`, `failed` | execution |
| `completed` | `archived` | execution |
| `failed` | `ready` | recovery only |

Three moves go beyond the proposal: `ready -> cancelled`, because the
runtime already cancels queued tasks; `resuming -> failed`, so a snapshot
that cannot be rebuilt does not leave the agent stuck; and
`waiting -> running` (added in S2b), so a wait that ends while the agent is
still in memory needs no detour through suspension. `completed`, `cancelled`,
and `archived` are terminal. Only `running` and `resuming` hold a worker.

`Lifecycle` wraps one agent's state and changes it only through
`check_transition`; a refused move leaves the state as it was.

## How the runtime drives it

| Runtime point | Moves |
|---|---|
| An agent is dispatched | `created -> ready -> running` |
| A parent submits a child task | `running -> waiting` |
| The parent's last unfinished child ends | `waiting -> running` |
| The agent returns its output (validation still follows) | `-> completed` |
| The agent fails or runs out of time | `-> failed` |
| Its task is cancelled, or the runtime shuts down | `-> cancelled` |

An agent that completes or fails while waiting first returns to `running`,
since there is no edge from `waiting` to either. Each move is published as
`Event::AgentLifecycleChanged { id, task_id, from, to }`. A failed agent is
done: a retry runs a new agent.

With an execution store (`Runtime::with_execution_store`), a writer task the
runtime owns saves the snapshot after each move and removes it when the
agent ends, so a slow disk never stalls the runtime. It numbers revisions
itself, so a failed save is retried at the same revision. `kotelid` sets the
store to `~/.koteli/runtime/<project-hash>/`; daemons started by tests keep
snapshots in memory. At start the daemon removes the snapshots a previous
run left, since nothing can resume those agents, and logs how many.

## Task records and restart

Only a daemon with `[subagents] run_coding_task = true` builds the runtime,
its stores, and the resume at start (I-098 S5); a default daemon keeps and
reads no task record, and `task list` lists no task.

With a task store (`Runtime::with_task_store`), the same writer keeps one
`TaskRecord` per task: saved when the task is created and each time it is
dispatched, and saved once more when it completes or fails, then with the
checks it was judged on and its timing. The runtime reads
this from its own events (`TaskCreated`, `TaskStarted`, `TaskCompleted`,
`TaskFailed`), which every path that registers or ends a task publishes. A
task the runtime cancels because it is shutting down is saved just before,
still unfinished, with the checks and timing it had so far: the daemon's
stop interrupted it.

`kotelid` keeps them in
`~/.koteli/runtime/<project-hash>/tasks/task-<uuid>.json`
(`FileTaskRecordStore`, written like snapshots: synced temporary file,
rename, directory sync). A record holds `record_version` (1), the task as
last saved, `saved_at`, for a finished or interrupted task its `checks`
and `timing`, and, since I-021, the plan the system last compiled for it
(`plan`: mode, runs-as, steps, reasons, unresolved, and the complexity
score as `task status` shows it; not the gateway's model output). `kotelid`
attaches the plan as each record is saved (`PlanKeepingStore`), and a
record with no plan omits the field, so it is written as before. A record
with a plan is refused by a daemon older than I-021 (unknown field), which
logs it and leaves it in place. Since I-033 S4, a merged task's record also
keeps `committed`: each file its commit changed, with the content hash it
held after the commit (`null` for a deletion), which `task status` compares
with the project to tell `STALE`; a record without it omits the field, and a
daemon older than I-033 S4 refuses one that has it, as with `plan`. Since
I-061 S4 it also keeps `commit`, the id of the commit that merged it, which
the Semantic World's `caused_by` edge uses; absent when there is none, and
refused by an older daemon in the same way;
`TaskRecord::decode` reads the version first and refuses another version,
unknown fields, and torn files. Unreadable records are logged and left in
place.

At start (`Runtime::with_previous_tasks`) a finished task returns to the
registry as it ended, with its checks, timing, and committed files, and publishes nothing;
every restored task's kept plan goes back to the plan log, so `get_task`,
`list_tasks`, `task status`, and `task stats` show and count it again. The
daemon keeps the newest 200 finished records and deletes older ones. Each
unfinished task returns as `Failed` with `TaskError::Interrupted` and
publishes `TaskFailed`, which saves it again as finished, so later restarts
show it the same way. It keeps the checks and timing the stop
saved: earlier attempts as they ended, and the attempt that was running as
`failed (interrupted)` without its agent or workflow duration, since how
long it ran is unknown. The usage log entry it gets then counts the
attempts that ended; the interrupted attempt's spend is not known. A record
without timing (written before the stop saved it) gives a dispatched task
one such attempt and a queued one none. The daemon then resumes the ones it
can on its own ([resuming at start](#resuming-at-start)); the rest wait for
`task retry`, which runs one again, resuming it when it can
([below](#resuming-an-interrupted-worker)). Children of an interrupted
coordinator come back the same way.

## Resuming an interrupted worker

Under `kotelid` each code worker saves a `WorkerCheckpoint` after every model
turn whose tool calls all answered (`ToolLoopObserver::after_tool_results`),
in `~/.koteli/runtime/<project-hash>/checkpoints/task-<uuid>.json`
(`FileCheckpointStore`, written like the other files). It holds
`checkpoint_version` (1), the conversation without its system prompt, the
files the worker created or modified with the hash each had before (as
text; a turn with a non-text staged file is not checkpointed), the turns
and tokens spent, the files handed to sub-tasks, and, once a review found
criteria unmet, where the task stands in its dispute rounds (`disputes`:
the criteria found unmet, the disputes waiting for the next review, and the
criteria already disputed), so a resumed worker may still dispute a finding
and never one twice. A model call or tool
call in flight at the stop is not in it and runs again; worker tools write
only to the in-memory overlay, so nothing outside ran twice, except that a
child a `spawn_subtask` started in that turn was interrupted too.

Steering asks survive a restart (I-059 S4b): `agent steer <id> ask` first
appends the text to `checkpoints/task-<uuid>.asks.jsonl` (0600, synced),
then puts it in the mailbox; `approve` and `deny` act on the live worker
only and are not kept. The worker counts the asks it moved into its
conversation, and each checkpoint records the count (`asks_taken`, written
only when not 0, so an older build still reads the checkpoint). A retry
that resumes the checkpoint copies the asks after that count into its own
task's file before the original's checkpoint is removed, and its worker
gets them before its next model turn, as the human messages they were
(its timeline shows them); a continuation after stale reads gets its own
untaken asks. An ask already in a checkpointed turn is not given twice; one
read after the last checkpoint, or never read, is. The file goes with the
checkpoint.

A retry after a change failed validation starts over, so the asks the
rejected attempt took went with its conversation; the runtime now adds
them to that attempt's retry feedback ("While it ran, the human asked (this
still applies): …"), in the same entry as the failed checks, so escalation
still counts one entry per rejected attempt (I-082 F25).

A human's control survives a restart too (I-072 S3): `agent steer <id>
interrupt` or `take-control` first keeps the request in
`checkpoints/task-<uuid>.control.json` (`{"format": 1, "control":
"interrupt"}`, replaced atomically), and `release` deletes it; a failure to
keep it is logged and the live worker is still steered. A retry that resumes
the checkpoint carries the request to its own task id, and its worker
starts under it: after `interrupt` it pauses before its first model call
(`Paused`), after `take-control` it is `Controlled`, waiting for the human
after every model turn and before every tool call; a decision on a tool
call is not kept, since the resumed worker repeats its turn and asks again.
A file of another format, or unreadable, is ignored with a warning, and the
worker runs alone. The file goes with the checkpoint. A resumed worker whose
conversation holds an `ask_human` asked without waiting and no answer to it
is told once that the question got no answer before koteli restarted, and
decides alone.

The runtime removes a task's checkpoint when the task ends, unless a daemon
stop interrupted it (`TaskError::Interrupted`, or shutdown's own
cancellations) or the model provider was unavailable for now
(`LLMError::is_provider_unavailable`: rate limited, overloaded,
unreachable, timed out, or not ready, after the HTTP client's own retries;
the attempt ends `failed (provider)`), and when an attempt is retried after
soft checks, since the next attempt starts over with their feedback. The
exception is an attempt whose change failed only `reads_unchanged` (a file
it read changed before the commit): the runtime keeps its checkpoint and
builds the next attempt with `BehaviorFactory::continue_behavior`, which
under `kotelid` resumes it in the same daemon run when the files it edited
are still as it found them. The continued worker gets its conversation, its
restored edits, the latest retry feedback (as data), and a note to read the
changed files again and finish; otherwise it starts over and the checkpoint
is dropped. A
worker keeps such a provider error typed (`SystemError::LLM`) instead of
folding it into an agent failure, and the delegation report tells the chat
model that retrying resumes the task. At start the daemon removes every
checkpoint whose task neither is unfinished nor ended interrupted or for an
unavailable provider.

`task retry` of an ended task with a checkpoint (`TaskService::retry_task_with`,
the `fresh` parameter of `retry_task`, `koteli-cli task retry --fresh`):

- reads every restored file's committed bytes; when all still hash as the
  checkpoint recorded, the retry resumes: its worker's overlay gets the
  restored files, its handoff ledger the handed-off ones, its budget is what
  the interrupted attempt left, and its conversation is the checkpoint's
  plus a note that its work was interrupted and unedited files may have
  changed. The resumed worker saves that state as its own checkpoint before
  its first model call, so failing again at once (a provider still
  unavailable) keeps the progress for the next retry;
- otherwise, or with `fresh`, or when the checkpoint cannot be read, it
  starts over and drops the checkpoint;
- answers which it did (`TaskRetriedResult.resume`, e.g. `resuming from turn
  7 with 3 restored files` or `starting over: src/lib.rs changed since the
  interruption`).

Only code workers resume: a task that now plans as a coordinator starts
over, and soft-check retries inside one daemon run stay fresh except after
stale reads alone. A delegation
retries a provider-failed task this way itself (see the
[conversational agent](../agents/conversational-agent.md#provider-outages)).

## Resuming at start

Since I-051 S2 ([ADR-0017](../adr/0017-interrupted-work-resumes.md)), the
agent snapshots a stopped daemon left are the list of what to resume (a
graceful stop keeps the snapshot of each agent it cancels, as it keeps the
task's record; a cancel by a human removes it): at
start `kotelid` reads the `task_id` of each, removes the snapshots, and once
the runtime runs, retries each such task as `task retry` would, but only when
its checkpoint resumes (`TaskService::resume_at_start`). A task stays
interrupted, with the reason in the daemon log (`a task the previous daemon
left running stays interrupted`), when it left no checkpoint, a file it
edited changed meanwhile (its checkpoint is then dropped, as `task retry`
drops it), it is one step of a split task (its coordinator's one commit no
longer runs), or it was itself resumed at start: the retry records the task
it resumes in `resumes`, and a task that carries `resumes` is never resumed
again on its own, so work that stops every daemon cannot loop. `task retry`
still works on every task that stayed interrupted.

When a resumed task that a conversation delegated (`session`) ends, the
daemon appends a notice to that conversation: a user message of untrusted
data with source `task_notice`, such as `Task <id> ("Fix the parser")
resumed after the daemon restarted and ended merged. koteli-cli task status
<id> shows it.`, with the names of failed checks when it failed. A notice
for a conversation whose turn is running is held in memory and written after
that turn ends, so the turn neither reads it as its input nor drops it.
Once the notice is stored, the daemon publishes `ConversationNoticeAdded`;
the TUI and the GUI reload a conversation they show that is idle, and show
the notice as a muted line, not as a prompt. The next turn's model reads it
as data. The conversation record does not change shape: a notice uses the
`trust` and `source` every stored message already has.

A merge gate a task reaches while no turn waits on it (a task resumed at
start) is asked in its conversation since I-051 S3b (ADR-0017 Decision 3).
In an `automate` conversation the merge is decided by `[sessions]
automate_merge` at once. Otherwise `ChatApprovals` parks the gate, posts a
notice (`Task <id> waits for your approval to merge its change. Send any
message in this conversation to be asked; …`), and the next turn that starts
in that conversation, from any client, asks the gate's usual
`merge_unverified` prompt before its model runs. A prompt that turn leaves
unanswered parks again. `koteli-cli task approve <id>` (`approve_task`,
`--deny` refuses) answers a parked gate from outside any chat, and is the
only way to answer one whose task has no conversation, which parks without
a notice. A gate nothing answers within 30 minutes is refused (`no turn in
the conversation answered, and no one ran koteli-cli task approve, within 30
minutes`), and every decision is recorded for the audit trail with who made
it (`the human in chat session …` or `the human using koteli-cli task
approve`).

## Suspension on provider outages

Since I-051 S3 ([ADR-0017](../adr/0017-interrupted-work-resumes.md) Decision
4), an attempt that fails because its model provider stays unavailable (the
errors `LLMError::is_provider_unavailable` names, after the HTTP client's own
retries) no longer ends its task when the task has a checkpoint to continue
from. The runtime instead:

- ends the attempt as `failed (provider)` in its timing, the outcome older
  daemons read, and moves the task `Running -> Suspended`, releasing its
  scheduler slot and keeping its checkpoint;
- after `SuspensionLimits::retry_after` (60 s) queues it again
  (`Suspended -> Queued`), and its next attempt continues from the checkpoint,
  as a stale-reads retry does; that attempt's first model call is the probe,
  so no other request is sent;
- suspends it again on the same failure, until `SuspensionLimits::limit` (30
  minutes) after the first suspension, past which the task fails `Failed
  (provider)` as before, its checkpoint kept for `task retry`.

The time a task spends suspended is off its time budget (its start moves
forward by it, as a human's gate answer is kept off), and `run_coding_task`
does not count it toward its wait deadline; the delegation's progress says
`suspended: the model provider is unavailable; …`. A task cancelled while
suspended stays cancelled, and a daemon stop records it interrupted, its
checkpoint kept for `task retry` (it ran no agent, so the next start does not
resume it on its own). A task without a checkpoint (one that completed no
model turn, a coordinator) still fails at once, and `run_coding_task`'s own
three cooldowns still resume those
([provider outages](../agents/conversational-agent.md#provider-outages)).

## Execution snapshots

`ExecutionSnapshot` is what the runtime needs to rebuild an execution
without process memory:

- `snapshot_version` (1) and the store `revision`;
- `agent_id`, `task_id`, `lifecycle_state`;
- `conversation_revision` and `permission_revision`;
- `last_processed_message_id`, an opaque id until the event system defines
  message ids;
- `cognitive_state_ref` and `world_state_ref`: versioned references, never
  copies of another layer's state;
- `pending_operations`, each with an `OperationStatus` from
  `not_dispatched` to `result_committed`. Only `not_dispatched` is safe to
  dispatch again: past that point the tool may have run.

`ExecutionSnapshot::decode` reads the version before the body and refuses
any version but 1, unknown fields, and torn files.

## Snapshot store

`ExecutionStore` is the port (`save`, `load`, `list`, `remove`). A save must
carry revision 0 for a new agent or one above the stored revision; anything
else is a `StaleRevision` error and writes nothing. `list` returns unreadable
snapshots beside the good ones, so one corrupt file neither blocks recovery
nor disappears silently.

`koteli_infrastructure::execution_store::FileExecutionStore` keeps one
`agent-<uuid>.json` per agent under
`~/.koteli/runtime/<project-hash>/`, where the hash is the first 16 hex
digits of BLAKE3 over the canonical project root. Each save writes a synced
temporary file, renames it over the old one, and syncs the directory, so a
crash leaves the previous snapshot readable.

## Tools without waiting and steering across a restart (design, I-072)

**Accepted by the user 2026-11-28 (I-072 S1), with every recommendation below. Decision 1 and the in-attempt half of decision 2 built by S2 ([asking mid-task](adaptive-orchestration.md#what-exists-today)), the note after a restart and decisions 4–5 by S3 ([resuming an interrupted worker](#resuming-an-interrupted-worker)).**

### Evidence

- `check_change {"wait": false}` (I-059 S4c) runs in `BackgroundChecks`,
  owned by the attempt: the worker's next turn takes its result
  (`take_user_messages` in `crates/agents/src/worker/events.rs`), and an
  answer given while it runs waits for it (`continue_after_answer`).
  Dropping the attempt cancels it.
- `ask_human` (I-041, `crates/agents/src/ask_human.rs`) blocks the tool
  call until the human replies, at most 2 questions per task across
  attempts, the wait moved off the deadline by the attempt's wait clock.
- `spawn_subtask` (`crates/agents/src/worker/spawn.rs`) blocks until the
  child settles, then stages its changes into the parent's work.
- Steering (`AgentSteer`): `ask` is appended to `<task>.asks.jsonl` beside
  the checkpoint and reaches a resumed worker (I-059 S4b); `interrupt`,
  `take_control`, and `release` only change the running worker's
  `AgentControlMode`, and `approve` / `deny` decide one waiting tool call.
  A restart resumes the worker from its last checkpoint in `Running`, so a
  human's pause or control is lost.

### Decisions

1. **`ask_human {"wait": false}`.** The tool returns at once ("asked; the
   answer joins a later turn"), the question goes to the human as today, and
   the answer joins the worker's next turn after it arrives, through the
   same path as a background check. At most one question pending at a time;
   the two-per-task limit is unchanged. While it is pending the worker
   works, so the wait clock does not move the deadline; only an answer the
   worker gives while its question is pending waits for the reply (as for a
   check), and that wait is on the wait clock.
2. **When the attempt ends first.** Dropping the attempt withdraws the
   question, as cancelling a waiting attempt does today; the question stays
   counted. After a restart the resumed worker is told its question was not
   answered before the restart (a note kept with its asks), so it neither
   waits for it nor asks it blindly again.
3. **`spawn_subtask` stays waiting** in I-072: its child's changes are
   staged into the parent's work, and staging while the parent edits needs
   its own design (the parent may not write the handed-off files, but its
   check and validation would see a moving change). Recorded as missing.
4. **Steering kept across a restart.** The daemon keeps the last control
   request per task (`interrupt`, `take_control`, `release`) in
   `<task>.control.json` beside the checkpoint, replaced atomically,
   removed by `release` and when the task settles. A resumed worker starts
   in the mode it names: `Paused` for `interrupt` (it stops before its first
   model turn), `Controlled` for `take_control`. A pending `approve` or
   `deny` is not kept: the resumed worker repeats the turn after its last
   checkpoint, and under control it waits again before each tool call, so
   the human decides the repeated calls (new call ids).
5. **Format.** `<task>.control.json` is a new persisted file with
   `format: 1` and the mode; a build that does not know it ignores it (the
   worker runs as today), and a newer format is ignored with a warning.

### Decided

Decisions 1 to 5, accepted 2026-11-28, decision 5's persisted change (a new
file, no change to an existing one) among them.

## Delivery slices

R1 came first. The remaining slices were reordered on 2026-11-02 to go
where time and tokens are actually spent (cold validation builds, retries
caused by timeouts, late compile feedback, colliding tasks) before restart
durability, which helps none of them:

| Slice | Outcome | Status |
|---|---|---|
| R1 | Lifecycle model, snapshots, store port, file store | Partial: built, not wired |
| S1 | Measure: per-task timing by attempt, check durations and timeouts, the validation corpus ([task system](task-system.md#timing)) | Current |
| S2a | Overlapping writes wait at dispatch ([scheduler](scheduler.md#overlapping-writes)); a human answering the completion gate is kept off the deadline ([workflow](workflow.md)) | Current |
| S2b | Clients skip event variants they do not know ([event system](event-system.md#versioning)); the runtime drives lifecycle states (adding `waiting -> running`), publishes lifecycle changes, and saves snapshots | Current |
| S3a | Warm validation: one persistent checkout and build directory per project under `~/.koteli/runtime/<project-hash>/validation/`, used by one validation at a time with the wait kept off the deadline, and a cold-start limit ([workflow](workflow.md#validation-workspace)) | Current |
| S3b | A timed-out check resumes in the warm slot and, if it still does not finish, is skipped (soft) or fails as unfinished (hard) instead of re-running the model; idle slots evicted at start | Current |
| S4 | Workers that may write get `check_change`: the validation's compile check on their edits so far, in the warm slot, five times per attempt ([workflow](workflow.md#worker-change-check)); cargo checks run without credential variables | Current |
| S5 | Consecutive tool calls declared `Shared` run together, including several delegations in one chat turn; progress routed by call id; tool-call durations ([chat agent](../agents/conversational-agent.md#concurrent-tool-calls)) | Current |
| S6 | Ordered plan steps: coupled targets split by call direction, later steps waiting for and building on earlier staged changes ([design](adaptive-orchestration.md#ordered-plan-steps-design), I-051 S4b) | Current |
| S7a | Tasks are recorded; after a restart unfinished ones return as failed, interrupted, and can be retried, and the newest 200 finished ones keep their checks and timing; leftover agent snapshots are removed ([task records](#task-records-and-restart)) | Current |
| S7b | Code workers checkpoint their conversation and edits after each completed turn; retrying an interrupted task resumes from it when its files are unchanged (`--fresh` starts over) ([resuming](#resuming-an-interrupted-worker)) | Current |

Later phases of ADR-0014 (unified input messages and deduplication, async
tool dispatch, agent mailboxes and reports, semantic state references, a
distributed runtime) are Future and unplanned.

## Verification and limits

- `cargo test -p koteli-core execution` covers every transition pair for both
  causes, snapshot round trips, version and unknown-field refusal, and pinned
  field names.
- `cargo test -p koteli-infrastructure execution_store` covers save and load,
  stale revisions, unreadable and misplaced files, removal, and per-project
  directories.
- A snapshot exists only while its agent runs; a clean shutdown cancels
  agents, so only a crash or a killed daemon leaves files behind, which the
  next start reads as the tasks to resume.
- `cargo test -p koteli-core suspend` covers a suspended task continuing,
  cancelled while suspended, and (`an_outage_past`) failing past the limit
  or without a checkpoint.
- `cargo test -p koteli-application resume` covers choosing what resumes at
  start and each reason a task stays interrupted; `conversations` covers a
  notice on an idle conversation and one held for a running turn.

## Related documents

- [ADR-0014: Durable Execution Runtime](../adr/0014-durable-execution-runtime.md)
- [Scheduler](scheduler.md)
- [Task System](task-system.md)
- [Event System](event-system.md)
- [Adaptive Orchestration](adaptive-orchestration.md)
