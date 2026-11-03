# Practical execution: measured waits, warm validation, and pause points

Status: done for now (S1-S5, S7a, S7b built; S6 waits for data) — 2026-11-02. Supersedes the deleted R2 draft.
Builds on ADR-0014 R1 (PR #105, merged). One slice per session; the
decisions below were all agreed on 2026-11-02.

## Goal

Delegated work gets faster and cheaper without losing accuracy:

- every wait is explicit, costs no tokens, and is never charged to a time
  limit meant for work;
- the system, not the model, decides where work must pause (dependencies,
  shared resources, overlapping writes, humans);
- validation stops rebuilding the project from nothing on every attempt;
- an infrastructure timeout never counts as the agent's mistake.

"Better than before" is measured: each slice names its metric and a guard
that must not regress (verdicts, tokens per task, the gate).

## What the code does today (verified)

| Area | Behavior | Where |
|---|---|---|
| Worker tools | read, search, grep, data, edit, write, code-graph queries, `spawn_subtask`, `dispute_review`. **No shell**: a worker cannot compile or test its own change. | `crates/agents/src/repository_tools.rs:27-38`, `crates/application/src/agent/factory.rs:467-483` |
| Chat bash | Only with `[agent_shell].mode` `transactional_host` or `oci`. Each call copies the whole workspace to a fresh temp dir; 60 s default, 120 s cap. | `crates/application/src/chat_tools/mod.rs:277-310`, `crates/infrastructure/src/tools/workspace_bash.rs:107,233`, `crates/infrastructure/src/process.rs:99` |
| Tool calls in one turn | Run one after another, each behind its own approval/steering decision. Shared by chat and workers. | `crates/core/src/tool_loop.rs:362,492` |
| Delegation | `run_coding_task` waits for the task to settle, so two delegations in one turn run one after the other. | `crates/application/src/daemon/chat/coding_task.rs:1-6` |
| Validation | After the agent finishes: copy the live repo (minus `.git`, `target`, `.koteli`) to a temp dir, apply the change, run `cargo check` (hard), `clippy` (soft), `cargo test` (soft) in sequence, 120 s each, with `CARGO_TARGET_DIR` inside the temp dir. Every validation is a cold build. | `crates/infrastructure/src/validation.rs:70,112,240-300,335-345,437` |
| Timeouts | A check that times out is reported as **failed**. | `crates/infrastructure/src/validation.rs:118-124` |
| Retries | Only soft validation failures retry (default 3, so up to 4 model runs). A failed hard check (compile error or TypeCheck timeout) ends the task with no retry. Repository errors are not retried. | `crates/core/src/runtime/outcome.rs:212-217`, `crates/infrastructure/src/workflow.rs:124-130`, `crates/shared/src/task.rs:106` |
| Split tasks | All steps start together; a child cannot depend on another; coupled targets are merged into one step (today's only "pause" between steps). The coordinator returns no changes, so the parent's validation re-checks the merged live repo: N steps cost N+1 cold validations, the N running at once. | `crates/core/src/execution_plan.rs:17`, `crates/core/src/runtime/submit.rs:35`, `crates/agents/src/coordinator.rs:226-246,382` |
| Slots | A task holds a worker slot from dispatch through validation, the completion gate, and commit. Default 5 workers. A parent waiting on children yields its slot until it ends. | `crates/core/src/scheduler.rs:176-182,228-256`, `crates/application/src/daemon/config.rs:15` |
| Deadlines | The agent phase keeps human waits off the deadline (`HumanWaitClock`); the workflow phase runs under a plain timeout, so validation and a human's gate decision are charged to the task. | `crates/core/src/message.rs:60-125`, `crates/core/src/runtime/outcome.rs:155` |
| Overlapping tasks | Two concurrent tasks writing the same file: the later commit is refused (`MergeConflict`) after a full attempt and validation, and the task fails. | `crates/infrastructure/src/repository/working_tree.rs:243`, `crates/core/src/runtime/outcome.rs:212` |
| Events | Clients decode events strictly; one unknown variant fails the subscription. New variants shipped this way before (`ChatTurnStarted`). | `crates/client/src/subscription.rs:216-222` |
| Timing data | Model latency and tokens per call exist (`AIThinkCompleted`, `LLMCallCompleted`). Tool calls and checks carry no duration. The orchestration benchmark uses the baseline validator (no real commands). | `crates/shared/src/event.rs`, `crates/core/src/validation.rs:19-25` |

## Measured on this repo

16 cores, idle machine, validation-style fresh `CARGO_TARGET_DIR`:

| Run | Time | Disk |
|---|---|---|
| Cold `cargo check`, all members | ~63 s | 1.4 GB |
| Warm `cargo check` after touching `koteli-core` | 3.0 s | |
| Warm `cargo check`, nothing changed | 0.4 s | |
| Cold `cargo test --no-run` | 120 s | 8.9 GB |
| Warm `cargo test` (build cached, tests run) | 13 s | |

Consequence: the cold Tests check cannot finish inside its 120 s on this repo
(120 s to build, then 13 s to run). It fails as a soft check, the task
retries, and every retry runs the model again to hit the same cold build.
Not measured: the exact check→clippy→test sequence end to end, and several
cold builds at once (5 workers sharing 16 cores).

## Correction to the earlier answer

Parallel bash and "three test commands in one turn" apply to the chat agent
only. Workers cannot run commands; their only compile feedback is validation
after they finish, where a compile error ends the task and a test failure
costs a full new attempt.

## Where time and tokens go

1. **Validation wall time** dominates each attempt on a Rust repo (cold
   builds), and it holds a worker slot throughout.
2. **Retries multiply tokens.** A timeout that is not the agent's fault
   triggers a full model re-run (soft) or kills the task (hard).
3. **Late feedback.** A worker that could check its change before finishing
   would fix a compile error for a few hundred tokens instead of losing the
   task.
4. **Collisions.** Overlapping concurrent tasks waste a whole attempt each.
5. Model calls themselves are network-bound and already overlap across
   agents; waiting costs no tokens today because nothing polls.

Items 1-4 are where the savings are. Restart durability (ADR-0014 R3/R4)
helps none of them and is moved last.

## Design principles

1. Measure first; keep a change only when its metric improves and its guard
   holds.
2. The system decides pause points from facts it has. The model never
   schedules.
3. A wait is visible (lifecycle `waiting` with a reason), burns no tokens,
   and is never charged to a work limit.
4. A check that did not finish is **incomplete**, not failed: re-validate the
   same change; never re-run the model for it.
5. Reuse, do not redo: build caches persist per project.
6. Keep the crate boundaries: pure policy in `koteli-core`, filesystem and
   processes in `koteli-infrastructure`, wiring in `koteli-application`.
7. Compatible by default: additive wire fields; new event variants only
   after a decision on client tolerance.

## Architecture

### 1. Waits

Generalize `HumanWaitClock` into `WaitClock` with typed reasons
(`Human`, `Children`, `Resource(key)`), overlapping waits counted once, and a
total per reason. `run_until` keeps excluding all waits from the deadline, as
it does for humans today.

- The workflow phase runs under the same clock (replacing the plain timeout
  at `outcome.rs:155`), so a queue wait or a gate decision stops being
  charged to the task.
- Waiting starts → lifecycle `running -> waiting`; all waits end →
  `waiting -> running` (new edge; R1's table and test change). The agent task
  forwards clock changes to the runtime inside its existing `select!`, no
  extra spawned task; the runtime stays the single writer of lifecycle state,
  publishes the change, and saves the snapshot (the R2 tracker, unchanged).
- Steering's 30-minute bound stays a per-reason bound on `Human`.

### 2. Pause points

| Point | Fact the system uses | Mechanism | Today |
|---|---|---|---|
| B needs A's result | top-level task dependencies | scheduler DAG, `TaskBlocked` | exists |
| Coupled targets | code-graph and reference coupling | merged into one step | exists |
| Parent needs children | child outcomes | parent yields its slot | exists, lifecycle not shown |
| Same build directory | resource key | resource queue | missing (cold builds instead) |
| Overlapping writes between tasks | each task's write set | dispatch waits while a running task's write set overlaps | missing (collides at commit) |
| Human decision | approvals, steering, gate | wait clock | exists, gate wait charged |
| Step B after step A, unmerged | plan step order | ordered steps | missing, deferred to data |

Write-set waits go in `Scheduler::can_run`: a queued task whose writable
paths overlap (path or directory prefix) a running task's waits as `ready`.
Children of one plan are disjoint by construction, so it only affects
independent tasks, which today collide.

### 3. Resource queue

A small async primitive in `koteli-core` (tokio is already a dependency):
`ResourceQueue` keyed by `ResourceKey`, a capacity per key, FIFO by task
priority then age, cancel-safe acquire, permit released on drop. Acquiring
registers `WaitReason::Resource` on the caller's clock. First users: the
validation slots; later the worker check tool and chat bash.

### 4. Validation

- **Warm slots.** Replace the temp-dir copy with K persistent slots per
  project under `~/.koteli/runtime/<project-hash>/validation/slot-<n>/`
  (`checkout/` and `target/`). Before a run, mirror the live repo plus the
  change into the checkout: write only files whose bytes differ, delete files
  absent from the source, leave the rest untouched so cargo's fingerprints
  stay valid. The `hashes_match` binding is unchanged.
- **Slots are a resource** (`validation:<project>`, capacity K, default 1).
  A validation waits for a slot instead of starting another cold build.
- **Timeouts measure work.** The clock starts after the slot is acquired. A
  slot with no completed build uses a cold timeout (config) for its first
  run.
- **Incomplete is not failed.** A timed-out check yields a new
  `WorkflowResult::Incomplete`; the runtime keeps the agent's output and
  re-validates the same change, bounded (no model run). If it never
  finishes: a hard check fails the task with "validation could not finish"
  (not "your change is wrong"); a soft check is recorded as skipped with its
  reason (verification `PARTIAL`, so a high-risk change goes to the human
  gate, as it does when cargo is missing).
- **Escape hatch.** `[validation] cache = false` restores today's cold temp
  dirs.

### 5. Worker self-check (decision)

A `check_change` tool for workers: run the validation's hard check
(`cargo check`) on the worker's current overlay in a validation slot, return
the first errors (bounded), at most N calls per attempt. No shell, no
arguments. It executes what validation already executes (build scripts,
proc macros), so it adds no new capability class, but it runs it more often.
Granted only where delegation is (`write` + `bash`, `coding_task.rs:41`).

### 6. Concurrency inside one turn (narrow)

Run consecutive tool calls concurrently only when every call in the group is
declared concurrency-safe by its tool (new `Tool::concurrency()`, default
exclusive), needs no confirmation, and the observer allows it (a worker under
human control never batches). Decisions still happen per call, in order,
before anything runs; results enter the conversation in the model's order.

- Safe: file reads, search, grep, code-graph queries, web fetch/search,
  `run_coding_task` (independent tasks; overlapping ones wait through §2).
- Never: edit, write, bash (two calls would reconcile into the same overlay),
  `spawn_subtask`.
- Real gain: chat turns that delegate several tasks or fetch several pages.
  Worker reads take milliseconds; batching them is not worth it.

### 7. Ordered steps (deferred)

`PlanStep { writes, after }`, with the coordinator holding a step until its
`after` steps merge (the runtime rule against child dependencies stays).
Today coupled work is serialized by merging it into one step, which already
gives the right order. Ordered steps help only long chains (smaller
contexts, localized retries). Built only if S1 shows large coupled groups.

## Conflicts found and their resolution

| Conflict | Resolution |
|---|---|
| Lifecycle `waiting` can only leave through `suspended` (ADR-0014) | Add `waiting -> running`; record it on the execution-runtime page (accepted ADRs are immutable). |
| `LifecycleState` lives in core; `Event` lives in shared | Move the enum to `koteli-shared`, re-export from core. |
| New event variants break older connected clients | Decide: accept (clients ship with the daemon, as before) or first make clients skip unknown variants while staying strict on frames, ids, and versions. |
| Workflow phase charges waits to the task deadline | Run it under `WaitClock` (§1). |
| `ValidationPipeline::validate` cannot report waits | Add a context parameter carrying the clock; update every implementation and fake. No task-local hidden state. |
| Persistent checkout vs cargo mtime freshness | Write only changed files; force their mtime past the last build start; equivalence tests (below). |
| Deleted files lingering in a checkout (`tests/*.rs` is auto-discovered) | Mirror deletes everything absent from the source; test it. |
| Disk: ~10 GB per slot on this repo | K = 1 by default, eviction of idle slots, documented location, `cache = false`. |
| Validating against a moving live repo | Unchanged from today (it already copies the live repo); write-set waits remove most collisions. |
| A timeout is a check failure today, feeding retries and verification | `Incomplete` outcome; re-validate without the model (§4). |
| Tool calls with approvals and steering are sequential by design | Decide per call first, then run the safe group; controlled workers never batch. |
| Two shell calls in one agent would race on the overlay | The shell tool stays exclusive. |
| Progress lines render "under the running tool call" (singular) | Route by `task_id` before enabling concurrent delegations; verify in the TUI and GUI. |
| Coordinator retries re-run all steps when the parent's integration validation fails softly | Out of scope; noted in `dev/gaps.md`. |
| Strict config resolver | New keys go in templates, docs, and the resolver with tests. |
| The daemon writes only under `~/.koteli` | Slots live under `~/.koteli/runtime/<project-hash>/`. |

## Slices

One session each; each ends with the full gate.

| # | Outcome | Metric (must improve) | Guard (must not regress) |
|---|---|---|---|
| S1 | Durations on checks and tool calls (optional fields), wait totals per task, retries by cause; a real-cargo validation benchmark on fixture repos (no model cost) | baseline recorded | wire compatibility (additive only) |
| S2 | `WaitClock`, lifecycle `waiting` + events + snapshots, workflow under the clock, `ResourceQueue`, write-set waits at dispatch | collisions → 0; wait time off deadlines | gate; existing timeout tests |
| S3 | Warm validation slots, cold timeout, `Incomplete` re-validation, eviction, config | validation time per attempt (63 s+ → seconds when warm); infra-caused retries → 0 | verdict equivalence warm vs cold on a corpus: pass, compile error, test failure, deleted test, renamed module, `build.rs` change |
| S4 | Worker `check_change` (if approved) | tasks failed by TypeCheck; tokens per task | security review; call bound |
| S5 | Concurrent safe tool calls; concurrent delegations | turn wall time with ≥2 slow calls | conversation order; approvals; steering |
| S6 | Ordered steps (only if S1 data supports it) | retries per long chain | plan tests |
| S7 | ADR-0014 R3/R4 (restart recovery) | — | — |

## Decisions (agreed 2026-11-02)

1. This order (S1-S7) instead of R2-R4.
2. Move `LifecycleState` to `koteli-shared`; add the `waiting -> running`
   edge.
3. Clients skip event variants they do not know (strict on frames, ids, and
   versions), before S2 adds new variants. Taken as the recommended side of
   the question; confirm if the other was meant.
4. Validation semantics: warm persistent slots (about 10 GB per slot on this
   repo, under `~/.koteli/runtime/`), `Incomplete` instead of failed on
   timeout, new `[validation]` config keys.
5. The worker `check_change` tool (S4).
6. Deprecate `AgentState` and the uncalled `Agent` struct (with S2's
   lifecycle work); remove them in a later release.
7. Idle-slot eviction may delete koteli's own cache dirs; the superseded R2
   draft is deleted.

## S1 plan: measure where a task's time goes

Outcome: each task records, per attempt, how long its agent ran, how long it
waited for a human, how long the workflow (validation, gate, commit) took,
how each check ran (duration, timed out), and how the attempt ended.
`task.list`/`task.get` carry it as an optional `timing` field and
`koteli-cli task status` shows it. A corpus test runs real cargo on fixture
crates and prints per-check durations: the cold baseline S3 compares against.

Moved out: tool-call durations go to the start of S5, the slice that uses
them; nothing reads them before.

| File | Change |
|---|---|
| `crates/core/src/validation.rs` | `CheckRun { duration_ms, timed_out }`; `ValidationResult.run: Option<CheckRun>` |
| `crates/core/src/runtime/timing.rs` (new) | `TaskTiming`, `AttemptTiming`, `AttemptEnd`, `FailureKind` (from the typed error, never its text) |
| `crates/core/src/runtime/{mod,dispatch,outcome,cancel}.rs` | Record queue time at first dispatch, one attempt per dispatch, the agent's run and human wait (mailbox clock), the workflow's duration and checks, and the end; `RuntimeSnapshot::timing` |
| `crates/infrastructure/src/validation.rs` | Time each command; `timed_out` from `ProcessError::Timeout` |
| `crates/infrastructure/src/workflow.rs` | The gate check records the human's decision time |
| 25 `ValidationResult` literals in 11 files | `run: None` |
| `crates/protocol/src/task.rs` | `TaskTiming`, `TaskAttempt`, `TaskCheckRun`; optional `TaskSummary.timing`; `TaskAttempt::line()` for every client |
| `crates/application/src/daemon/tasks.rs` | Readings carry timing; the summary maps it |
| `TaskSummary` literals without `..Default` | `timing: None` |
| `apps/cli/src/commands/task/query.rs` | `Queued` row and one row per attempt |
| `crates/infrastructure/tests/validation_corpus.rs` (new, ignored) | Six scenarios with real cargo: pass, compile error, failing test, deleted test file, renamed module, `build.rs` change |
| Docs | `docs/core/task-system.md`, `docs/core/workflow.md`, `docs/quality/testing-strategy.md`, `docs/core/execution-runtime.md` (slice order), `dev/gaps.md`, `CHANGELOG.md` |

Behavior: none changes. Scheduling, verdicts, retries, and existing fields
stay as they are. Wire: one additive optional field; older clients ignore it
and older daemons omit it.

Tests: committed, retried-then-committed, cancelled, agent-failed, and
deadline attempts each record the right end and durations; a check run
carries a duration; a 1 ms limit marks a check timed out; DTO field names
pinned and an old payload without `timing` decodes; the CLI shows the rows.

## S2 split

S2 is split by value. S2a does the two changes that remove wasted work and
false timeouts; S2b adds visibility. The resource queue moves to S3, where
validation slots are its first user, so it never ships unused.

### S2a plan: overlapping writes wait, human gate waits off the deadline

| File | Change |
|---|---|
| `crates/shared/src/task.rs` | `targets_overlap(a, b)`: equal paths, a directory target and a path under it, or `.` |
| `crates/core/src/scheduler.rs` | Keep each running task's writable targets and parent; `can_run` refuses a queued task whose targets overlap a running task outside its own ancestry; report each newly blocked task once |
| `crates/core/src/runtime/dispatch.rs` | Publish `TaskBlocked(task, [running task])` once per new write wait |
| `crates/core/src/message.rs` | `HumanWaitClock::waiting()` guard that ends the wait on drop |
| `crates/core/src/workflow.rs` | `complete_task` takes the workflow's wait clock |
| `crates/core/src/runtime/outcome.rs` | The workflow runs under that clock (`run_until`) instead of a plain timeout |
| `crates/infrastructure/src/workflow.rs` | The completion gate's question runs inside the guard |
| Docs | scheduler, workflow, task system, execution runtime, gaps, changelog |

Ancestry is exempt because a coordinator's targets contain its children's.
Tests: overlap rules; a second overlapping task stays queued until the
first ends, then runs; a descendant is never blocked by its ancestor;
disjoint tasks run together; a blocked task is reported once; a workflow
whose human answer outlasts the task's remaining time still commits; the
driver marks the wait while the gate asks.

### S2b plan: unknown events, lifecycle events, snapshots

| File | Change |
|---|---|
| `crates/client/src/subscription.rs` | An event frame whose envelope decodes but whose event does not is skipped (cursor advanced, counted, logged), in `recv` and while draining on `close`; frames, ids, and versions stay strict |
| `crates/shared/src/lifecycle.rs` (new) | `LifecycleState` moves here; core re-exports it |
| `crates/core/src/execution/lifecycle.rs` | Adds `waiting -> running`; tests follow |
| `crates/shared/src/event.rs` | `Event::AgentLifecycleChanged { id, task_id, from, to }` |
| `crates/core/src/runtime/` | Per-agent lifecycle: `created -> ready -> running` at dispatch, `running -> waiting` when a parent submits a child, back to `running` when its last child ends, then `completed`, `failed`, or `cancelled`; each change published and saved through an optional `ExecutionStore` by a writer task the runtime owns; the snapshot is removed when the agent ends |
| `crates/application/src/daemon/` | `ResolvedDaemonConfig::execution_home`; the bootstrap builds `FileExecutionStore` from it and logs snapshots a previous run left |
| `apps/kotelid` | Sets `execution_home` to `~/.koteli`; tests that bootstrap a daemon leave it unset, so they never write under the user's home |
| `crates/core/src/agent.rs` | `AgentState` and `Agent` deprecated |
| Exhaustive event matches | Graph ignores it; the CLI prints it |
| Docs | execution runtime, event system, gaps, changelog |

A failing agent that was waiting first returns to `running` (its wait
ended), since the lifecycle has no `waiting -> failed` edge.

## S3 split

### S3a plan: warm validation slot

| File | Change |
|---|---|
| `crates/core/src/message.rs` | `HumanWaitClock` becomes `WaitClock` (it now marks slot waits too), `HumanWait` becomes `WaitGuard`; deprecated aliases for one release |
| `crates/core/src/validation.rs` | `ValidationPipeline::validate` takes the workflow's `WaitClock` |
| `crates/infrastructure/src/validation.rs` | Optional warm slot: one persistent checkout and build directory per project, used by one validation at a time; the wait for it is marked on the clock; the proposal is materialized as today, then mirrored into the checkout (changed files written, absent files deleted, the rest untouched); a cold limit for the slot's first build |
| `crates/infrastructure/src/execution_store.rs` | `project_runtime_dir(home, project_root)`, shared by snapshots and slots |
| `crates/application/src/daemon/{config,bootstrap}.rs` | `[validation] cache` (default true) and `cold_timeout_secs` (default 900); the slot lives under `execution_home`, so only `kotelid` gets one |
| Every `ValidationPipeline` implementation and caller | The new parameter |
| `crates/infrastructure/tests/validation_corpus.rs` | Every scenario again, in order, through one warm slot: same verdicts |
| Docs | workflow, configuration, execution runtime, gaps, changelog |

The resource queue of the design is, for K = 1, the slot's lock; a general
queue waits for a second user.

### S3b plan: timeouts are not verdicts, idle slots evicted

Kept inside `koteli-infrastructure`, so the runtime's retry rules do not
change:

- In a warm slot, a cargo check that timed out is run again on the same
  change, at most twice more: cargo keeps every crate it finished, so each
  run resumes the build. No model run.
- A soft check that still does not finish (or times out without a slot) is
  recorded as `Skipped`, its reason naming the timeout: verification reads
  `PARTIAL`, a high-risk change goes to the human gate, and no retry re-runs
  the model. A hard one stays `Failed`, saying validation could not finish.
- Each validation touches `last-used` in its slot; at start the daemon
  deletes slots idle longer than `[validation] idle_slot_days` (default 14,
  0 keeps them).

Tests: a timed-out check resumes and passes; a soft check that never
finishes is skipped with the timeout in its reason, a hard one fails; an
idle slot is deleted, a recent one kept, `0` keeps all.

## S4 plan: workers check their change

Agreed 2026-11-03 with two refinements of §5:

- Who gets it: every task is built with `bash: false`, delegated ones too,
  so the grant is a worker that may write, with writable targets, under a
  daemon with a warm slot and cargo. Validation already runs the same check
  on every such task's finished change. Without a slot each call would be a
  cold build, so it is not offered.
- Validation's cargo inherited the daemon's environment, provider keys
  included. Credential-like variables are now removed from every cargo
  check (registry tokens kept).
- The tool loop has no wait clock, so the slot wait is bounded (30 s) and
  answered "no verdict" instead of marked.

| File | Change |
|---|---|
| `crates/core/src/validation.rs` | `ChangeCheck` port |
| `crates/infrastructure/src/validation.rs` | `CommandValidationPipeline` implements it (content checks first, bounded slot wait, short-format diagnostics, 40 lines); `checks_changes()`; env scrub |
| `crates/agents/src/check_change.rs` (new) | `CheckChange` tool over the worker's overlay, five calls per attempt |
| `crates/application/src/agent/factory.rs` | `with_change_check`; offered to writing workers |
| `crates/application/src/daemon/bootstrap.rs` | Passes the pipeline when it can answer |

## S5 plan: concurrent safe tool calls

| File | Change |
|---|---|
| `crates/core/src/tool.rs` | `ToolConcurrency` and `Tool::concurrency` (default exclusive); `Tool::invoke(&ToolCall)` |
| `crates/core/src/tool_loop.rs` | Decide each call in order; batch consecutive shared calls (at most 8) polled in place; observer hears results as they finish, the conversation gets them in order; `on_tool_result` takes the duration; `allows_concurrent_tools` |
| Tools | Reads, search, grep, data, code graph, `describe_image`, web, `run_coding_task` shared |
| `crates/core/src/chat.rs`, `crates/agents/src/worker/` | Chat allows batching; a worker only while `Running` |
| `crates/shared/src/event.rs` | `AgentNodeToolCall.duration_ms` (optional) |
| `crates/application/src/daemon/chat/coding_task*` | Progress per call (`ProgressSink::for_call`), questions one at a time |
| `crates/core/src/chat.rs`, `crates/protocol/src/agent_loop.rs` | `ToolProgress.call_id` (optional on the wire) |
| `apps/tui`, `apps/gui` | Progress routed by call id; the TUI keeps a pending question across other calls' events |

Found while planning: the TUI dropped a pending question on any later
event, and a second question replaced the first. Sequential calls made
that safe; concurrent delegations would have cancelled each other's gate.
`futures` is not a `koteli-core` dependency, so batches are polled in place
instead of adding one.

## S7a plan: interrupted tasks survive a restart

Agreed 2026-11-03 ("S7a only"). Found while planning: the task registry is
in memory too, so agent snapshots alone could never be recovered; the chat
turn that delegated a task dies with the daemon; and the worker's
conversation and edits are in memory. Resuming (ADR R3/R4) is S7b, built
only if restarts are seen to cut long tasks short.

| File | Change |
|---|---|
| `crates/core/src/execution/task_record.rs` (new) | `TaskRecord` v1 (version read first, unknown fields refused), `TaskRecordStore` port |
| `crates/shared/src/error.rs`, `crates/core/src/runtime/timing.rs` | `TaskError::Interrupted`, `FailureKind::Interrupted` (`interrupted` on the wire) |
| `crates/core/src/runtime/` | The snapshot writer also saves records on `TaskCreated`/`TaskStarted` and removes them on `TaskCompleted`/`TaskFailed`; shutdown's own cancellations keep theirs; `with_task_store`, `with_interrupted_tasks` restores them as failed at start |
| `crates/infrastructure/src/task_record_store.rs` (new) | `FileTaskRecordStore` under `runtime/<hash>/tasks/` |
| `crates/application/src/daemon/bootstrap.rs` | Removes leftover agent snapshots, restores records (only with `execution_home`) |

Found while building: a graceful stop cancels running tasks, which would
have removed their records, so a normal restart would still have lost them.

## S7b plan: resume an interrupted worker

Agreed 2026-11-03 ("retry resumes"). Workers checkpoint after each turn
whose tool calls all answered; `task retry` of an interrupted task resumes
when every restored file's committed hash still matches, else starts over
and says why; `--fresh` always starts over. Code workers only.

| Area | Change |
|---|---|
| `koteli-core` | `WorkerCheckpoint` v1 and `CheckpointStore`; `after_tool_results` hook; the runtime removes checkpoints on every ending but an interruption, and on a soft-check retry |
| `koteli-agents` | The worker saves checkpoints; the change tracker restores edits with their original hashes; the input resumes |
| `koteli-infrastructure` | `FileCheckpointStore` |
| `koteli-application` | `Resumes` (check at retry, hold for the retry's worker); the factory restores the overlay, handoff, and budget; bootstrap removes stale checkpoints |
| protocol, client, CLI, kotelid | `RetryTaskParams.fresh`, `TaskRetriedResult.resume`, `task retry --fresh` |

Found while building: the change tracker reads baselines from the overlay,
so restored edits would have been bound to their own bytes; a soft-check
retry would have resumed the rejected attempt after a stop.

## Risks

- A warm slot that disagrees with a cold build would merge broken code: the
  equivalence corpus and the `cache = false` hatch cover it.
- A cold first build still exceeds 120 s: the cold timeout covers it, and
  `Incomplete` keeps it from costing model runs.
- Write-set waits could starve a task behind a long-running one: FIFO by
  priority then age, and the waiting task's deadline is not charged.
- Measurement fields grow events: optional and bounded.

## Progress log

- 2026-11-02 — Design drafted after reading the worker tools, tool loop,
  validation, workflow, retry, scheduler, coordinator, wait clock, and
  client decoding. Measured cold and warm cargo on this repo. No code.
- 2026-11-02 — All decisions agreed. S1 built on `feat/validation-measurement`:
  per-attempt timing in the runtime, `CheckRun` on checks, `timing` on
  `TaskSummary`, CLI rows, and the validation corpus (seven scenarios,
  about 4 s, so it runs in the gate instead of being ignored). Tool-call
  durations moved to S5. Next: S2.
- 2026-11-02 — S2 split by value. S2a built on `feat/explicit-waits`
  (stacked on S1): overlapping writes wait at dispatch with one
  `TaskBlocked` each, ancestry exempt; the workflow runs on a
  `HumanWaitClock` and the gate's question is a human wait. The resource
  queue moved to S3 with its first user. Next: S2b.
- 2026-11-02 — S2b built on `feat/lifecycle-events` (stacked on S2a): the
  client skips unknown event variants; `LifecycleState` lives in
  `koteli-shared` with `waiting -> running`; the runtime drives lifecycle
  states, publishes `AgentLifecycleChanged`, and saves snapshots through a
  writer task; `kotelid` alone sets the store; `AgentState` and `Agent`
  deprecated. Next: S3.
- 2026-11-02 — S3a built on `feat/warm-validation`: `WaitClock` (renamed,
  aliases kept), `validate` takes it, a warm slot per project under
  `execution_home` with mirroring, a slot lock whose wait is marked, a cold
  limit, `[validation] cache` and `cold_timeout_secs`; the corpus runs warm
  too and keeps every verdict. Next: S3b.
- 2026-11-03 — S3b built on `feat/incomplete-checks`, inside
  `koteli-infrastructure`: timed-out checks resume in the warm slot (twice
  at most); a soft one that never finishes is skipped with the reason, a hard
  one fails as unfinished; `last-used` marks and `idle_slot_days` eviction at
  start. The runtime's retry rules are unchanged. Next: S4.
- 2026-11-03 — S4 built on `feat/check-change`: `ChangeCheck` port, the
  pipeline answers it in the warm slot, the `check_change` worker tool (five
  per attempt), factory and bootstrap wiring; cargo checks drop credential
  variables. Savings need a real model to measure. Next: S5.
- 2026-11-03 — S5 built on `feat/concurrent-tools` (stacked on S4):
  consecutive shared calls run together (two 300 ms calls: under 550 ms,
  against 600 ms one after another, in the tool-loop test); delegations
  among them; progress by call id; one gate question at a time; tool-call
  durations. Next: S6 only if the timing data shows long coupled chains;
  otherwise S7.
- 2026-11-03 — S7a built on `feat/durable-tasks` (stacked on S5): task
  records, interrupted tasks restored as failed and retryable, leftover
  snapshots removed, shutdown's cancellations keep their records. S6 and
  S7b wait for real-use data.
- 2026-11-03 — Not-done follow-ups on `feat/not-done-followups`: the CLI
  labels delegation progress with its task; each attempt records its
  `check_change` use (`task status` shows it); finished tasks keep a record
  with their checks and timing (newest 200) and come back after a restart.
  S7b (resume) is next, on the user's word.
- 2026-11-03 — S7b built on `feat/resume-interrupted`: worker checkpoints,
  resume through `task retry` when files are unchanged, `--fresh`, cleanup.
