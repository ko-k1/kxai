---
title: Workflow
tags: [execution, pipeline, validation, commit]
related: [../architecture/architecture.md, ../agents/agent-model.md, task-system.md, repository-model.md, ../quality/testing-strategy.md]
glossary: [Validation Pipeline, Change Proposal, Workspace View, Observability]
priority: required
reading_order: 3
---

# Workflow

Status: **Current — code-task validation and commit workflow, which runs only
with `[subagents] run_coding_task = true` (I-098 S5); a chat turn on a default
daemon writes its files in place without it** as of 2026-11-14.

## Current execution path

```text
submit task
  → runtime validates and schedules task
  → behavior factory creates worker/coordinator
  → worker snapshots its file scope
  → model uses repository-backed tools against a private write overlay
  → change tracker creates hashed FileChange values
  → workflow validates an isolated materialized WorkspaceView
  → repository optimistic preflight and multi-file commit
  → runtime records the reliable worker outcome and publishes observation events
```

The runtime is the authoritative writer of task/scheduler state. Broadcast
events are for observation; task completion does not depend on a subscriber
receiving every event.

## Worker workspace

`CodeWorkerAgent` handles file-scoped code tasks from an immutable validated
context. Its repository is a `WorkspaceRepository` overlay wrapped by
application-composed capabilities. Repository read/search/grep tools see
overlay writes; write tools modify only the overlay.

The initial repository snapshot seeds `ChangeTracker` with base Blake3 hashes.
This preserves conflict detection even when a write-only task is not permitted
to receive base file content. A successful write becomes:

- `Create` when no base content existed;
- `Modify` with a required `old_hash` when base content existed.

The current worker tool catalog does not expose deletion or rename. The core
`WorkspaceView` and filesystem repository support validated delete changes;
rename is explicitly unsupported.

When a task's execution plan has several steps
([adaptive orchestration](adaptive-orchestration.md#what-exists-today)),
`CoordinatorAgent` creates one child per step, writing that step's group of
targets, and waits on reliable runtime snapshots. The parent
yields scheduler execution capacity while waiting, so its children can run at
a concurrency limit of one. Failed children cancel unfinished siblings; an
incomplete outcome snapshot cannot be treated as success. When a parent's
attempt ends without a commit — it fails, times out, or is retried — the
runtime cancels the children it left unfinished, so none commits for an
attempt that is over. Under `kotelid` no child commits itself: a
coordinator's step stages its accepted change and the coordinator
proposes every current step's change as its own once all merged, and an
implementer's sub-agent (`spawn_subtask`) stages into the implementer's
work, so either way the split task lands in one commit, or not at all
([one commit per split task](adaptive-orchestration.md#one-commit-per-split-task-design)).

## Validation workspace

`ValidationPipeline` is a core port. The filesystem implementation receives a
`WorkspaceView`, not a base path plus an unbound list of changes.

`WorkspaceView` validates and normalizes the change set:

- unique portable project-relative paths;
- no repository-internal `.koteli/store` path;
- no old hash on create;
- required old hash on modify/delete;
- no replacement bytes on delete;
- no rename operation.

`CommandValidationPipeline` copies the repository to a temporary directory,
excluding `.git`, `target`, and `.koteli/store`, refuses links/reparse points,
checks each modify/delete original hash, and applies the proposed bytes there.
Without a warm slot, cargo commands run in that temporary directory with a
temporary target directory: every validation is a cold build. The base
checkout is never the command working directory.

With a warm slot (`with_warm_slot`, set up by `kotelid` per
[`[validation]`](../architecture/configuration.md)), the temporary copy is
mirrored into the slot's persistent checkout: files whose bytes differ are
written, files the copy lacks are deleted (cargo discovers `tests/*.rs` and
modules by location), and the rest keep their timestamps so cargo rebuilds
only what changed. Commands then run there with the slot's persistent target
directory. One validation uses the slot at a time; another waits, and the
wait is marked on the workflow's `WaitClock`, so it is not charged to that
task's deadline. Each check's limit starts when its command starts; until the
slot has finished one build the limit is the cold one (900 s by default). The
validated hashes are read from the slot's checkout, the bytes actually built.
On this repository a warm `cargo check` after a one-crate change took 3.0 s,
against about 63 s cold. The validation corpus runs every scenario both cold
and through one warm slot and requires the same verdicts.

Cargo commands never see the daemon's credentials: variables whose names
carry `SECRET`, `PASSWORD`, `TOKEN`, `API_KEY`, or `CREDENTIAL`, or end in
`_KEY`, are removed from their environment, since a build script can print
what it reads into output an agent sees. Cargo's own registry tokens
(`CARGO_REGISTRY_*`, `CARGO_REGISTRIES_*`) stay, so private dependencies
still resolve.

With `[validation] sandbox = "oci"` the cargo checks run in the
`[agent_sandbox]` container, offline, after the host fetches the
dependencies into the slot; a runtime failure fails the check hard and
nothing falls back to the host
([security model](security-model.md#workspace-validation-and-commit-binding)).

## Worker change check

A worker that may write gets the `check_change` tool when the project has a
warm slot and cargo (so only under `kotelid`). With `[validation] sandbox =
"oci"` it fetches the dependencies on the host and builds in the container,
as validation does; a runtime failure there answers "no verdict". By default
it takes no arguments and the worker waits: it builds the worker's overlay as it stands (`cargo check --workspace --quiet
--message-format=short`) in the same slot validations use, and returns up to
40 diagnostic lines, so a compile error costs another turn instead of the
task. `UTF-8`, `SourcePolicy`, and `Semantic` run first, and a change they
refuse is not built. The tool waits at most 30 s for the slot (the tool loop
has no wait clock, so a longer wait would be charged to the deadline), uses
the normal limit even for a first build, and never resumes; a busy slot or an
unfinished build answers "no verdict". Five checks per attempt. Its answer is
a hint: validation still checks the finished change. The port is
`koteli_core::validation::ChangeCheck`; `CommandValidationPipeline`
implements it and reports through `checks_changes()` whether it can answer.
Each attempt records how many checks its agent ran and how many passed or
found compile errors; `koteli-cli task status` shows them on the attempt's
row.

Without waiting (I-059 S4c): `check_change {"wait": false}` builds the edits
made so far in the background and answers at once ("Check started…"); the
worker keeps working, and the result joins its next model turn after the
build ends, as a message beginning `check_change result, started without
waiting:` with the text a waiting call returns. One such check runs at a
time (another is answered "has not reported yet" and builds nothing); it
counts toward the five and in the attempt's record. A worker that answers
while its check still builds waits for it: a failed or refused check sends
the result back for one more turn, a passed one lets the answer stand. The
check belongs to the attempt and is cancelled when the attempt ends.

## Current checks

| Check | Current behavior | Default hardness |
|---|---|---|
| `UTF-8` | Modified/created text must be UTF-8 | hard |
| `TypeCheck` | `cargo check --workspace --quiet`; skipped when the materialized root has no `Cargo.toml`. A passing check still fails when the change creates a `.rs` file under a package's `src/` that no `mod` line declares (a `.rs` file beside it, or `D.rs` for a file in `D/`), naming where to declare it, since `cargo check` never read it; crate roots (`src/lib.rs`, `src/main.rs`, `src/bin/`), files the manifest names, and packages using `#[path]` or `include!` are exempt (I-084 R3) | hard |
| `Lint` | `cargo clippy --workspace --quiet --no-deps -- -D warnings`; skipped when the materialized root has no `Cargo.toml` | soft |
| `SourcePolicy` | Rejects `unsafe {` and the API-key names `OPENAI_API_KEY` and `ANTHROPIC_API_KEY` in proposed bytes; running a process (`std::process::Command`) is allowed since I-083 F32 | hard |
| `Tests` | `cargo test --workspace --quiet --no-fail-fast`; skipped when the materialized root has no `Cargo.toml`. A test that also fails without the change does not fail it (I-085 S2, below) | soft |
| `Semantic` | Confirms every proposed path is writable in the task scope | hard |
| `files_written` | Fails a worker's attempt that wrote no file, before every other check and the build; never run for a coordinator's own output ([design](#an-attempt-that-wrote-no-file-design)) | soft |
| `writes_unchanged` | Fails a change whose written file no longer holds the version it was made from and cannot be merged onto the new one (changed, removed, or created by someone else): before validation, and when the repository refuses the commit as a `MergeConflict`; retried, never fatal ([design](consistency-model.md#commit-conflict-resolution-design)) | hard |
| `rebased` | Passes, soft, when the workflow merged the change onto newer versions of files it wrote and every check after it ran on the merged files; listed first ([design](consistency-model.md#commit-conflict-resolution-design)) | soft |
| `entities` | Fails, soft, when a file the change wrote moved on and a definition the change touched also changed there since the task read it: the workflow does not merge it, and the attempt runs again on the current file; names each definition and the world version of its change, or that it changed outside koteli ([Semantic World](../semantic/semantic-world.md#what-exists-today), I-055 S4) | soft |

The names describe current behavior: `UTF-8` is not a parser, `SourcePolicy`
is not a vulnerability scanner, and `Semantic` is not tree-sitter interface
analysis.

Every result is `Passed`, `Failed`, or `Skipped`. Disabled checks are skipped.
Every Cargo check, `check_change`, and the `test:` criteria listing select
the whole workspace (`--workspace`, I-085 S1): at the root of a workspace
that is itself a package, cargo otherwise selects only that package, and a
member the root does not depend on was never compiled, linted, or tested
(reproduced 2026-12-05: a member that did not compile and another member's
failing test both passed). In a virtual workspace the flag changes nothing.
A chat turn's `run_checks` runs the same Cargo checks on the project as it
is, with no task, no baseline runs, and no commit, and reports up to 40
lines of each check's output
([chat tools](../agents/conversational-agent.md#built-in-tool-contracts),
I-085 S3). It runs them where the turn's `bash` runs (ADR-0025 Decision 5,
I-098 S4b): in the project with its own build output on the host, so a
check after the model's own identical build rebuilds nothing, or in the
container under `[agent_shell] mode = "oci"`; each check has the cold limit
(`[validation] cold_timeout_secs`), since the project's build output may be
cold. Under `[subagents] run_coding_task = true` it runs in the slot, on
the project with the turn's uncommitted files.
If Cargo is unavailable, required Cargo checks fail and optional checks skip.
When the materialized root has no `Cargo.toml`, the three Cargo checks (and a
worker's own `check_change`) build the manifest nearest above the changed
files instead, with `--manifest-path <dir>/Cargo.toml` after the subcommand
(I-083 F30: live, a model's new crate in `clipq/` merged code that did not
compile while every check skipped). They skip when no changed file is in a
crate (a non-Rust workspace has nothing for them to build) or when the change
spans several crates below the root, since checking one would pass the
others; content checks (`UTF-8`, `SourcePolicy`, `Semantic`) still run.
Any failed result rejects commit; `is_hard` determines whether the resulting
`WorkflowResult::ValidationFailed` is marked fatal for retry policy, with one
exception (I-083 S6, `workflow::fails_fatally`): a failed `TypeCheck` of a
task that is no step of a split one is retried with the compiler's error,
since a model fixes the error it is shown and a new crate that failed to
compile once ended its task live; a step's compile error stays fatal, for
its parent's re-plan. A change that creates the manifest it builds (a new
project) runs `Lint` without `-D warnings`, so style lints do not fail it;
an existing project keeps `cargo clippy -- -D warnings`, unless its code
without the change already fails that line: when `Lint` fails, validation
lints the project as it was, and if that fails too it judges the change
without `-D warnings` and says why (I-083 S11). `Tests` is judged the
same way by test (I-085 S2): when it fails and its output names each failed
test with the target cargo would rerun it with (`-p legacy --lib`), the
same command runs on the project without the change, in the same slot,
and the change fails only for tests that failed with it and not without
it. Its message then starts `failed with this change: …`, quotes what those
tests printed, and ends `already failing without it: …`; when every failed
test failed before too, `Tests` passes with `already failing without this
change, so they do not fail it: …`, which the delegation report quotes, and
a `test:` criterion naming one of them is unmet. An output that does not
name its failed tests (a test target that did not compile, a test binary
that crashed, output cut off, a run in a microVM, whose streams arrive
interleaved), or a run without the change that cannot be read, keeps the
failure as it was. A failed compile's
message leaves out warnings when the output holds an error. An
accepted change returns `WorkflowResult::Committed { commit, checks }` with
every result it was accepted on, skipped ones included. The runtime keeps each
task's results from its latest validated attempt and serves them as
`RuntimeSnapshot::checks`; the delegation report quotes them.

Each Cargo check records how long its command ran and whether it was stopped
at its time limit (`ValidationResult::run`, read from the process error's
type, never its text). A timeout says nothing about the change, so it is not
treated as a verdict: in a warm slot the same check runs again, at most twice
more, each run resuming the build (cargo keeps every crate it finished). A
soft check that still does not finish is reported `Skipped` with the timeout
as its reason, so the task is not sent back to its agent for it; the
verification state reads `PARTIAL`, and a high-risk change goes to the human
gate. A hard check that does not finish stays `Failed`, its message saying
validation could not finish. Checks
computed in memory carry no run. Without a warm slot every check gets a fresh
build directory inside the copied workspace, so each validation is a cold
build: on this repository a cold `cargo check` took about 63 s and a cold
`cargo test --no-run` 120 s, against a 120 s limit per check (measured
2026-11-02, 16 cores). The [warm slot](#validation-workspace) is what
`kotelid` uses instead.

Between an accepted validation and the commit, a task whose risk is high and
whose checks assess below `VERIFIED` asks the driver's `CompletionGate`
(`koteli_core::completion_gate`). An approval adds a passed `CompletionGate`
result naming the approver and commits; a refusal adds a failed hard one with
the reason and returns a fatal `ValidationFailed`, so no retry asks again. A
driver built without a gate refuses (`RefuseAll`); the daemon's gate asks the
human whose chat delegated the task ([adaptive orchestration](adaptive-orchestration.md#what-exists-today)).
The `CompletionGate` result records how long the human took to answer. The
workflow runs under the task's remaining time on a `HumanWaitClock`
(`WorkflowDriver::complete_task` takes it): the driver marks the gate's
question as a human wait, so the answer is not charged to the deadline, as a
human steering an agent is not. Every check still is.

The daemon wraps the validation pipeline in `ReviewingPipeline`: once the
checks above accept a high-risk change, or an elevated-risk change that
states acceptance criteria, it adds a `Review` result from an
independent model review of the change against those criteria. A grounded unmet criterion is a soft failure (the change is
retried with the finding); a passed or skipped review only adds its result.

## Exact-byte binding

After checks run, the materialized proposed files are hashed. Workflow accepts
the report only when that map exactly equals the hashes computed from the
`WorkspaceView` bytes. It then submits those same changes to the repository.

The repository rechecks every original hash under its mutation lock before
changing a file. Therefore:

- a broken overlay cannot pass by validating the unchanged base;
- a validator cannot silently replace a proposed file and commit different
  bytes;
- concurrent base changes cause an optimistic conflict;
- validation failure or hash drift leaves the base unchanged.

This binding is an application invariant, not an OS sandbox around Cargo or
build scripts. See the [security model](security-model.md).

## Commit and failure handling

The workflow creates a `ChangeProposal` only after scope and validation pass.
Filesystem commit stages all new bytes and backs up every affected original
before installation. Ordinary mid-commit failures restore all changed files.

A daemon shutdown does not interrupt a commit: the commit runs detached from
the workflow task, and the runtime calls `WorkflowDriver::quiesce`, which
refuses new commits and waits (bounded at 30 s) for in-flight ones, before it
aborts workflow tasks. Tasks still validating are aborted; validation writes
nothing.

A crash or kill may still leave `.koteli/store/transactions/<id>`. The next
`kotelid` start undoes an unfinished commit from its manifest, or keeps a
recorded one, and logs it; residue it cannot prove safe still stops startup
with `RepoError::InterruptedTransaction`
([repository model](repository-model.md#multi-file-transaction-behavior)).

## Runtime outcome and retry

Worker success/failure is returned over the runtime's reliable internal
outcome channel. The runtime applies the terminal transition once, releases
dependents or propagates terminal dependency failure, and then publishes
observation events. Retry creates a fresh schedulable attempt while preserving
the task graph and retry feedback according to the runtime state-machine
contract.

There is no implemented universal human-approval engine for architectural or
API changes. Interactive destructive chat tools use confirmation; batch task
workflow authorization comes from task scope, tool permissions, capabilities,
validation, and repository preflight.

## Observability

Runtime and worker events expose task state, agent/tool activity, model
telemetry, validation failure, and terminal outcomes. The event journal,
which `kotelid` keeps on disk
([durable journal](event-system.md#durable-journal)), and the broadcast
streams are operational observability, not a tamper-evident audit log;
security decisions are recorded in it as the
[audit trail](security-model.md#audit-trail).

## An attempt that wrote no file (design)

**Accepted by the user 2026-11-14 (I-025 S1); built by I-025 S2.** Where
Evidence describes the code, it describes it before S2. What runs now:

- The code prompt says a task's result is the change written to its target
  files (`crates/agents/src/worker/prompt.rs`).
- A worker whose model answers with no file written gets one push-back per
  attempt, naming its targets, through the tool loop's
  `continue_after_answer`, so the push-back's turn counts against the
  attempt's turn and token limits (`crates/agents/src/worker/events.rs`).
- `TransactionalWorkflowDriver::complete_task` refuses an empty change that
  is not a coordinator's (`AgentOutput::coordinated`) with a failed soft
  `files_written` check, before reads, validation, or the build slot. The
  task retries with "no file was written: …" as feedback and, once its
  retries are spent, ends `RetryExhausted`. The delegating chat's tool
  result is then `Err`, naming the check. A split task whose step wrote
  nothing does not merge.
- The default `mock` provider writes nothing, so a task delegated on it now
  ends `RetryExhausted` instead of merging an empty change (accepted by the
  user 2026-11-14).
- Seen live 2026-11-14 (I-025 S3) on a scratch daemon, against a stub model
  whose worker answers only in prose: each of the task's 4 attempts got the
  push-back and wrote nothing, the task ended `RetryExhausted`, and the
  chat's tool result began `error: Coding task … failed after its retries`
  and read `Nothing was committed.` and `Verification (by the system):
  FAILED (failed: files_written)`; the project was unchanged. On the same
  daemon a worker that wrote its target merged in 2 model turns, with no
  push-back.

A delegated
task names at least one writable target, but nothing requires its worker
to write one. A worker that answers in prose and writes no file is
committed and reported as a merged change. I-024 S3's
[recorded run](adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2)
saw this twice on a real model: both of its merges were one model turn with
no tool call.

### Evidence

- **Every task can write.** `build_task` refuses a task with no target and
  gives every target `Scope::ReadWrite` (`crates/application/src/daemon/tasks.rs:341`,
  `:370`). Only agents create tasks (ADR-0012), through `run_coding_task`,
  and the tool tells the chat the change "is validated … then
  committed" (`crates/application/src/chat_tools/coding_task.rs:48`). No
  task kind expects a report instead of a change: `kind` is a free label
  (`:72`).
- **The worker's prompt invites prose.** The default system prompt says
  "Describe non-file findings (analysis, research, reports) in your final
  answer" (`crates/agents/src/worker/prompt.rs:33`).
- **The loop ends on the first answer without a tool call**
  (`crates/core/src/tool_loop.rs:381`), and the worker returns whatever
  writes its tracker holds, empty or not (`crates/agents/src/worker/mod.rs:186`,
  `:220`). `check_change` already tells a worker that has written nothing
  "nothing to check" (`crates/agents/src/check_change.rs:98`), but nothing
  stops it from finishing.
- **The workflow accepts an empty change.** `complete_task` scopes,
  validates, gates, and commits whatever it is given; nothing tests for
  zero files (`crates/infrastructure/src/workflow.rs:129-297`). Validation
  then runs on the unchanged project. In I-024's runs `Tests` was disabled,
  so the result was `PARTIAL`. With tests enabled the checks of an
  unchanged project that builds all pass, so the empty change would be
  `VERIFIED`. That follows from the code; it was not seen live.
- **A sub-task's empty change is staged as one.** `StagingRegistry::stage`
  keeps an empty change (`crates/core/src/staging.rs:42`), and the
  coordinator lands the union of its steps' staged changes
  (`crates/agents/src/coordinator.rs:416`). A step that wrote nothing merges
  silently next to the steps that did.
- **A coordinator legitimately proposes no change of its own** when
  staging is off: its children committed (`coordinator.rs:422`, test
  `without_staging_a_coordinator_proposes_no_change`). `kotelid` always
  turns staging on (`crates/application/src/daemon/bootstrap.rs:409`,
  `:687`).
- **The runtime merges it.** `handle_committed` moves the task through
  `Passed` to `Merged` and publishes `CommitAccepted` and `TaskCompleted`
  (`crates/core/src/runtime/outcome.rs:418`).
- **The chat is told it is done.** The report says "Coding task … merged:
  its change is committed (verification …)", returns `Ok`
  (`crates/application/src/daemon/chat/coding_task/report.rs:212`, `:379`),
  and, when tests ran, tells the chat not to re-run the build or tests to
  confirm it (`:371`).
- **Only a soft validation failure is retried.** A non-fatal
  `ValidationFailed` retries the task with its reasons as feedback
  ("Your previous attempt failed validation: …",
  `crates/core/src/runtime/outcome.rs:606`, `:688`). Any other error,
  agent errors included, fails the task at once. `FailureKind` is
  serialized into task records (`crates/core/src/runtime/timing.rs:72`), so
  a new variant is a persisted change. A check's name is a string, as
  `reads_unchanged` already is (`crates/core/src/workflow.rs:13`).

### Options

| Option | Gains | Costs |
|---|---|---|
| A. The workflow refuses an empty change from a worker: a soft check (`files_written`) fails with "the attempt wrote no file to its targets", so the task retries with that feedback and, once retries run out, ends `RetryExhausted` with the check named | Deterministic and in the system, not the prompt; covers every worker, sub-tasks included; reuses retry, feedback, `task stats`' failed checks, and the report's failure path; no new state or failure class | A task where nothing needed changing burns its retries and then fails; the check must not fire on a coordinator's own output |
| B. The worker pushes back once: when the loop ends with no write and no turn limit, it adds "You have written no file…" and runs the loop again in the same conversation | Fixes the common case inside one attempt, at one more model turn, with the context already read | A prompt, not a guarantee: a model can answer in prose twice; alone it fixes no report |
| C. A distinct outcome for "nothing needed changing": a new terminal state or failure class, and a tool the worker calls to claim it | Reports a legitimate no-op honestly instead of as a failure | A wire and persisted change (`TaskState` or `FailureKind`, ask-first); a claim the system cannot check; no evidence yet that such tasks occur |
| D. Only the report changes: a merge whose commit wrote no file says so and returns `Err` | Smallest change | The task is still `Merged`; `task stats`, a parent's verification, and `CommitAccepted` still count it as a change |

### Recommendation

A and B together, B first in the attempt and A as the guarantee.

- **B** in the code worker (`crates/agents/src/worker/mod.rs`): one
  push-back per attempt, stating the targets and that a change must be
  written with the file tools.
- **A** in `TransactionalWorkflowDriver::complete_task`, before
  validation: an empty `Proposed` from a worker fails a soft
  `files_written` check, which costs no build. `Proposed` says whether it
  came from a worker, and a coordinator's own output passes it. A
  sub-task's empty change is refused like any other, so it is never
  staged.
- After the last retry the report is the ordinary failure report: the
  check's message, then the worker's final answer. So a task that truly
  needed no change reaches the chat as "no file was written", with the
  agent's reason, and is not counted as merged.
- C waits for evidence that legitimate no-ops are common; D is subsumed by
  A.
- The prompt line inviting prose answers stays for chat-free uses of the
  generic prompt, but the code prompt says a task's result is its written
  targets.

**Build slice (S2)**, seen failing first:

1. A worker whose scripted model answers once in prose, then writes its
   target after the push-back, merges in one attempt.
2. A worker that answers in prose every time is retried with the
   `files_written` feedback and ends `RetryExhausted`. The delegating chat's
   tool result is `Err` and says no file was written.
3. In a split task, a step that writes nothing is refused, and the parent
   does not merge with that step's targets missing.
4. A coordinator without staging still merges with an empty change of its
   own, and a worker that writes its targets merges as before.

### Constraints

- No new `TaskState`, `FailureKind`, or event; the check name is a new
  string in task records' checks, which readers already treat as open.
- One push-back per attempt, so a resumed attempt cannot loop on it, and
  its turn counts against the attempt's turn and token limits.
- The check runs before validation and the build slot, so a refusal costs
  no build.

### Unknowns

- How often a small model ignores the push-back. S3's live check, with a
  stub that answers only in prose, showed the refusal, not the rate. A paid
  replay on `ministral-3b-2512`
  ([recorded run](adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2))
  pushed back 3 of 71 attempts and none then failed `files_written`: too
  few for a rate.
- Whether the independent review (AO7) ever saw an empty diff. A runs
  before it, so the review no longer can.
- Whether any user relies on delegating a report-only task. Nothing in the
  tool's description offers it, and C stays open if one does.

### Decisions (accepted 2026-11-14)

- Build A and B as recommended (the user: "both").
- The check is named `files_written`: like `reads_unchanged`, it names the
  condition that must hold (the user left the name to the best fit).

## Related documents

- [Repository model](repository-model.md)
- [Security model](security-model.md)
- [Task system](task-system.md)
- [Agent model](../agents/agent-model.md)
- [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
