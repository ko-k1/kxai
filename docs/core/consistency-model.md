---
title: Consistency model
tags: [consistency, transactions, conflict]
related: [scheduler.md, workflow.md, repository-model.md, ../operations/semantic-indexing.md]
glossary: [Snapshot, Change Proposal, Conflict Detection]
priority: required
reading_order: 5
---

# Consistency model

Status: **Current — file-level behavior with per-turn stable reads for task
workers, held against task commits, chat-turn commits, and chat undo, and a
line merge of a task's change onto a written file that moved on, and a chat
turn's whole-file writes checked against what its conversation saw; Future
semantic design
([stable snapshot reads design](#stable-snapshot-reads-design),
[commit conflict resolution design](#commit-conflict-resolution-design),
[transitive impact design](#transitive-impact-design))**
as of 2026-12-23.

## Current behavior

Workers receive a `WorkspaceRepository` with a private in-memory write overlay.
Tool writes do not mutate the base repository immediately. Reads first consult
the overlay, then fall through to the live base repository.

A task worker under `kotelid` reads one version of the project per model turn.
The daemon's shared repository is wrapped in a `PinningRepository`
(`crates/core/src/snapshot_pins.rs`): before a task's commit writes, it reads
what each changed file holds and pins that version, or its absence, into every
running task worker's overlay that has not staged the file or pinned it
already. Reads, `exists`, `glob`, and the version a write is based on prefer
the pin, so for the rest of that turn a modified or deleted file reads as it
was and a created one is absent. Before each model turn, after its stale-read
notices are applied, the worker drops its pins and sees the files as they are
then; if it read a pinned version, which the commit's own notice cannot name
(it is decided before those reads), the turn is told those files are out of
date. A failed commit removes the pins it set. At most 32 MiB of pinned
versions per worker; a pin past that drops the worker's pins, so it sees the
current files early. `reads_unchanged` still checks every read at commit: a
worker that read a pinned version and did not read the file again after the
notice fails it and retries, as before.

A chat turn under `kotelid` commits through the same registry: the daemon
wraps each turn's base repository in `PinningRepository::for_chat` with the
turn's root relative to the task repository's root, so a chat commit pins
what it replaces into running task workers exactly as a task commit does,
under the paths the workers use. Once a chat commit lands, the repository
hands its files (path and new-content hash) to the runtime, which sends the
stale-read notice described below, naming the chat session instead of a
task. A daemon in memory mode, and chat outside the daemon, do not pin.

What the paragraph above and the next one say of a chat turn holds for one that
stages its writes, on a daemon with `[subagents] run_coding_task = true`. By
default a chat turn writes in place
([ADR-0025](../adr/0025-commands-and-writes-in-the-project.md)): it has no
commit to check or pin for, and its check is at the write. `write_file` refuses
to replace a file that changed since the conversation last read or wrote it, in
that turn or an earlier one, or that it never opened
([conversational agent](../agents/conversational-agent.md#a-file-that-changed-since-it-was-read)).
A staged turn's `write_file` refuses the same, before its commit would.

A staged chat turn's overlay commits its own changes. Each change is based on
the version of its file the overlay last read from the base; a file the turn
never read is based on the version at its first write. The commit refuses a
change whose file no longer holds that version, so a turn that rewrites a file
from a stale read gets a merge conflict instead of erasing the newer edit. A
turn that reads the file again, for example after a task it delegated
committed to it, edits the newer version. The `bash` tool and command tools
run in a private copy of the workspace: taking the copy records nothing, and
a file the command changed or deleted is based on the bytes the command was
given, so its change commits unless the file moved on after the copy.

Before execution, the workflow captures the task-scoped base content and
hashes. A worker returns proposed file changes, which are checked against:

- the task's writable path/capability scope;
- the original content hash;
- the current base content;
- the exact materialized workspace used for validation;
- the files the worker read and did not change, which must still hold the
  version it last read.

A task worker's change is checked against what it read, not only what it
wrote: the overlay records the hash of each file read from the base, and the
workflow compares the files the worker left unchanged with them before
validation and again right before the commit, the second time under a lock
every commit through the workflow holds. When one changed or is gone, the
attempt fails a hard `reads_unchanged` check that is not fatal, so the task
is retried within its retries; the next attempt is told which files to read
again. When nothing else failed, that attempt continues the stale one from its
checkpoint (its conversation and edits) instead of starting over, unless a
file it edited changed too
([execution runtime](execution-runtime.md)). Chat turns keep committing on
the files they wrote.

A running task does not wait for its own commit to learn this. When a task
commits, the runtime looks at each other task whose worker is still at work
and finds the changed files its overlay read, or based a change on, at a
version other than the one committed. Each such worker gets the files and the
committing task in its mailbox, and they join its next model turn (or keep it
working if it was about to finish) with an instruction to read them again; its
running attempt records them, which `task status` shows as `stale:`, and the
runtime publishes `TaskStale`. A chat turn's commit, and the undo that takes a turn
back (`chat_agent.undo`), are handled the same way:
the notice names the chat session, the attempt records it in `chat_stale`
(`stale: … (changed by chat <session>)` in `task status`), and the runtime
publishes `TaskStaleByChat`. A worker that reads them again bases its change
on the newer version and passes `reads_unchanged`; one that does not still
fails it.

What a worker relies on without reading it is guarded by its assumptions
(I-077 S3): the same commits mark an assumption about a definition they
changed `invalidated`, tell the worker, and publish
`TaskAssumptionInvalidated`; the soft `assumptions` check refuses its commit,
before validation and under the commit lock, until it is restated or
withdrawn ([cognitive state](../semantic/cognitive-state.md#what-exists-today)).

The same commit also reaches tasks that read only a file depending on a
changed one. The runtime asks the task code graph which indexed files name a
changed `.rs` file (the `module_graph` dependents: a `use` or qualified path
leading to it) and tells each worker that read such a file, unchanged, and has
not read the changed file at its committed version: the notice names the read
file, the changed file, and the line of the edge, and asks the worker to read
the changed file and check that its change still fits. The attempt records
the edges, which `task status` shows as `affected: y.rs:3 uses x.rs`, and
`TaskStale` carries them. They are advice only: a dependent read never fails
`reads_unchanged`.

The notice also reaches one hop further. A file that names such a dependent
is reached through it: a worker that read `c.rs`, which uses `b.rs`, which
uses the changed `a.rs`, is told that `c.rs` may also be affected through
`b.rs`, in a separate, weaker part of the notice. It is told only when it did
not read `b.rs` (a file it read was named directly), only when `c.rs` is no
direct dependent itself, and about at most 5 such files per notice, by path.
The edge's `via` names the middle file, and `task status` shows it as
`affected: c.rs:7 uses b.rs → a.rs`. The code graph answers both hops in two
scans of its index, whatever the number of changed files (about 240 ms for a
five-file commit on this repository, debug build). The
[transitive impact design](#transitive-impact-design) gives the measured
reasons for stopping at two hops.

Validation runs against the proposed overlay, not an unrelated base checkout.
A successful proposal is committed through the repository transaction path.
If the base content changed after the worker's original read, the proposal is
rejected rather than silently overwriting the newer file.

Filesystem multi-file commit preflights every operation, stages replacements,
keeps backups, installs changes, records the resulting snapshot, and restores
the previous state on ordinary in-process failures. This is failure-atomic for
handled errors, not a durable cross-process transaction log.

## Current guarantees

- agent-facing paths pass through the capability-aware project resolver;
- worker writes remain private until workflow validation and commit;
- expected-content hashes detect same-file concurrent modification;
- scoped snapshots and rollback restore files represented by the snapshot;
- runtime task transitions are single-writer and event broadcasts are
  observational;
- validation and commit refer to the same proposed workspace/change set.

## Current limits

- pins hold a task worker's reads for one model turn, not its attempt: a
  stale read is still detected at its commit and retried, not rebased;
- task and chat-turn commits and a daemon chat undo pin; edits outside the
  daemon do not: they are seen live mid-turn and caught by `reads_unchanged`
  at the worker's commit;
- the code graph and code map answer from the live index, not the pin;
- a resumed worker's reads from before the restart are not checked, nor are
  files read only by a command in its private copy;
- only task and chat-turn commits and a daemon chat undo tell running tasks
  that their reads went stale: an edit outside the daemon does not; an undo's
  notice is `TaskStaleByChat` naming the conversation, with no mark that it
  was an undo;
- dependents are at most two hops of the Rust module graph, at file level,
  from the index as it stands when the commit lands (it is not refreshed
  first): files three or more hops away, a second hop past a middle file the
  worker read, second-hop files past the fifth in one notice, files that
  depend through traits or macros or that are not Rust, and an index not
  built yet, give no notice;
- an edit outside the daemon can land between the last read check and a
  task's commit, and so can a chat turn's commit or undo: it pins, but does
  not take the workflow's commit lock;
- a staged chat turn's change is checked against the last version the turn read,
  not the version its model reasoned from: a later read moves that version
  forward;
- a chat turn's `write_file` compares versions just before it writes, with no
  lock between: a change that lands in that moment is still replaced;
- rebase is a line merge of written files only
  ([conflict resolution design](#commit-conflict-resolution-design)): a task
  whose change was made from a version of a file it wrote that has since
  moved on (a chat turn's commit or undo, or an outside edit) is merged onto
  the new version and validated again when only written files moved on,
  each is a modified UTF-8 file of at most 32 KiB whose base the overlay
  kept (4 MiB in all), and no region was edited by both; otherwise it
  fails the retryable `writes_unchanged` check and its next attempt starts
  over. A file that moves again during the merged change's validation
  fails the check too (one merge per attempt). A resumed attempt has no
  bases for files staged before the restart;
- there are no semantic, symbol, interface, or ownership locks;
- no cross-process/distributed transaction coordinator exists;
- no configurable Strong/Eventual/Causal consistency levels exist;
- empty-directory shape is not represented as a first-class snapshot value;
- a process crash can interrupt filesystem transaction cleanup.

## Future design

**Future.** The current optimistic check generalizes from file bytes to the
world an agent reasoned about ([ADR-0010](../adr/0010-semantic-world-direction.md)):

- **Versioned world.** State changes advance a world version; an agent records
  the version, entity versions, assumptions, and evidence it reasoned against.
- **Validate before commit.** A proposal commits only if those preconditions
  still hold — today's original-content hash is the byte-level special case.
  Otherwise the runtime re-observes, then rebases or replans; it does not
  retry blindly.
- **Explicit conflict.** Contradicting evidence produces a `CONFLICT` state,
  never silent last-write-wins for semantic claims.
- **Dependency-aware invalidation.** A change suspends or replans only the
  work that depends on what changed, instead of stopping everything.

See [Semantic Consistency](../semantic/semantic-consistency.md) and
[Cognitive Transaction](../semantic/cognitive-transaction.md). Semantic locks
([ADR-0003](../adr/0003-semantic-locking.md)), stable snapshot reads,
distributed leases, and configurable consistency levels also remain Future.
The semantic crate now serves the syntactic code graph
([ADR-0007](../adr/0007-syntactic-code-graph.md)); it resolves no types and
supplies none of these capabilities.

See [Repository Model](repository-model.md), [Security Model](security-model.md),
and [Semantic Indexing](../operations/semantic-indexing.md).

## Stable snapshot reads design

**Accepted by the user 2026-11-10 (I-006 S1); S2 built it for task commits
(Current behavior above); chat-turn commits and their notices remain
Future.** A task worker's reads come from one version of the project for
the length of a model turn, instead of each read seeing whatever the base
holds at that moment. It does not add rebase, locks, or consistency levels,
and it leaves chat turns as they are.

### Evidence

- **Reads fall through live.** `WorkspaceRepository::read`
  (`crates/core/src/repository.rs`) serves a staged file from the overlay
  and reads every other file from the base on every call; `exists` and
  `glob` merge the live base too. Nothing is cached, so two reads of one
  file in a turn can return different bytes.
- **What is recorded is the last read.** `remember_read` overwrites the
  stored hash on every read, so `unstaged_reads` is "the version last
  read", and a worker that read file A, then its dependent B after another
  task changed both, holds B new and A old with no record of the mix.
- **The commit check is serializable.** `stale_reads`
  (`crates/infrastructure/src/workflow.rs`) re-hashes every unstaged read
  against the base at commit and fails `reads_unchanged` (hard, retried)
  for any that moved; a retry that failed only that check continues from
  its checkpoint (`continue_behavior`, `crates/core/src/agent.rs`).
- **Notices already arrive between turns.** On a task's commit,
  `notify_stale_reads` (`crates/core/src/runtime/outcome.rs`) walks the
  running agents' overlays (`agent_reads`), finds reads the commit replaced
  and reads that depend on a changed file, and delivers `StaleReads` before
  the agent's next model turn, plus `Event::TaskStale`. Chat-turn commits
  and outside edits send none.
- **Old bytes are in hand at commit.** `FilesystemRepository::commit`
  (`crates/infrastructure/src/repository/filesystem/implementation.rs`)
  reads each modified or deleted file under its mutation lock for the
  conflict check, before writing; `FileChange` itself carries only
  `old_hash`. Task and chat-turn commits both pass through it; edits made
  outside the daemon do not.
- **Who collides.** Overlapping writable targets already wait for each
  other (`TaskBlocked`), so a stale read is a file one task reads while
  another writes it: typically coordinator siblings whose steps are split
  by coupling and read each other's targets.
- **How often.** Unknown. The offline benchmark has no concurrent-commit
  scenario, and the only durable journal on the development machine
  (19 events) holds no `TaskStale` and no `reads_unchanged` failure.

### Options

| Option | For | Against |
|---|---|---|
| A. Per-file read cache: a file reads back the bytes of its first read for the attempt | Smallest change; repeat reads stable | No cross-file consistency (A old, B new still mixes); a file first read after a commit is new |
| B. Pinned version through commit pre-images: at attempt start a worker pins the project version; a commit hands each running worker the old bytes of files it changes (or "absent" for a create), and the worker's reads prefer them | One consistent version for daemon commits, files read or not; memory only for files committed during an attempt, shared by `Arc` across workers; no copy at start | Outside edits stay visible live; needs a hook inside the commit that runs before the write |
| C. Private copy at attempt start, as the shell's private copy does | Stable against outside edits too | Copies the project per attempt (time and disk); a worker could no longer pick up a sibling's commit at all |
| D. Pin a git commit or tree | Cheap, content-addressed | Needs a git repository and a clean or stashed tree; dirty, untracked, and ignored files break it; shelling out or a new dependency |

**What the commit accepts** is a second, separate choice:

| Commit rule | For | Against |
|---|---|---|
| S. Keep `reads_unchanged` (serializable) | No write skew: a change is never built on a version that is gone | The pin prevents mixed reasoning but not the retry; a worker still re-reads after a notice |
| SI. Check only written files (snapshot isolation) | A task whose read file moved on still commits, so no retry | Write skew: two tasks each correct alone can commit a broken pair (a renamed function and a caller written against the old name), caught only by validation if at all |

### Recommended shape (option B, rule S)

1. **Pin at attempt start.** Each worker overlay records the base as it is
   when its attempt starts; it has no copy, only a map of pre-images.
2. **Pre-images at commit.** A pin registry inside the daemon's repository
   wrapper captures, under the commit's mutation lock and before the write,
   the old bytes (or absence) of every path the commit changes, and gives
   them to every running worker overlay that has not staged that path and
   has no pre-image for it yet. A file the worker already read keeps the
   bytes it read either way.
3. **Reads prefer the pin.** `read`, `exists`, and `glob` consult the
   overlay, then the pre-images, then the base. A file a commit created is
   absent to the pinned worker; a file it deleted is still there.
4. **Advance with the notice.** When `StaleReads` is delivered before the
   worker's next model turn, its pin moves forward: the pre-images for that
   commit are dropped at once, so the worker sees the whole commit together
   and is told which files changed. A chat-turn commit advances the pin the
   same way at the next turn, with a notice that names its files. WHY at
   the turn boundary: within one turn the model reasons over one version;
   between turns it is told what moved, so nothing changes under it unseen.
5. **Commit rule S.** `reads_unchanged` stays as it is, as the guarantee
   and as the backstop for outside edits, which the pin cannot see.
6. **Memory only.** Pre-images live in memory and die with the attempt; a
   resumed worker pins afresh at resume (its earlier reads stay unchecked,
   as today). No persisted format.
7. **Bounded.** Pre-images are shared per commit and freed when the last
   pinned worker advances or ends; a cap on their total bytes, past which a
   worker is advanced early with a notice, keeps a long attempt during a
   large commit from holding memory.

What this buys: a worker never reasons over a mix of versions inside a
turn, and a chat-turn commit no longer changes files under a task worker
without a notice. What it does not buy: fewer retries. That needs rule SI
or rebase, both decisions for later.

### Constraints

- No new dependency and no persisted schema under the recommendation.
- The pre-image hook must run inside the repository's mutation lock, or a
  worker can read the new bytes before it holds the old ones.
- `TaskStale` gains no required field; a chat-turn notice is a new event or
  an additive field ([compatibility](../../.agents/rules/compatibility.md)).
- The code graph and code map answer from the live index, not the pin;
  they can still describe newer code than the worker's reads.
- `kotelid` runs on Linux and Windows; nothing may depend on file-system
  snapshots or copy-on-write file systems.

### Unknowns

- How often stale reads happen with real models; S2 should add a benchmark
  scenario with two concurrent siblings to count them.
- Whether a turn with many tool calls is long enough for mixed reads to
  matter, or whether the existing between-turn notice already covers most
  of the risk.
- The right pre-image cap; S2 should measure a large commit during a long
  attempt.
- Whether the code map should be built from the pin, which would need a
  per-version index.

### Decisions (accepted 2026-11-10)

1. Option B (pins through commit pre-images), not a read cache, copy, or
   git pin.
2. Commit rule S: keep `reads_unchanged`; no write skew. (Rule SI would
   change the S2 acceptance to "commits without a retry".)
3. Pins advance at the worker's next turn, together with the notice, and
   chat-turn commits notify too.
4. Memory only, with a byte cap; no persisted format, and resume pins
   afresh.

Open after acceptance: chat turns commit through a per-turn
`FilesystemRepository` of their own (`crates/application/src/chat_tools/mod.rs`),
not the daemon's shared one, so a hook in the shared repository's commit
does not see them; the user chose to build task commits first (S2)
and leave chat-turn commits and their notices to a later slice. That slice
(I-007) wraps each daemon turn's repository over the same registry and adds
`TaskStaleByChat`. I-009 commits a chat undo (`crates/application/src/chat_undo.rs`)
through the same pins and reuses `TaskStaleByChat` (user decision, no schema
change).

## Commit conflict resolution design

**Accepted by the user 2026-11-19 (I-036 S1): R1 then R2 with B1, a line
merge written here, a 32 KiB cap per file. Built: R1 (I-036 S2, step 1
below) and R2 with B1 (S3, steps 2 and 3); see
[current limits](#current-limits).** The Evidence below describes the code
before S2.
What the system does when a task's validated change cannot commit because
the project moved on under it. The recommendation turns that conflict from
a failure into a retry, then lets the system merge the two versions itself
when they do not touch the same lines, and checks the merged change again.
It keeps commit rule S ([decisions above](#decisions-accepted-2026-11-10)),
and adds no locks, world versions, or consistency levels.

### Evidence

- **Two kinds of conflict, two endings.** At commit the workflow checks
  two things (`complete_task`, `crates/infrastructure/src/workflow.rs`):
  - A file the attempt *read and left unchanged* moved on. `stale_reads`
    fails the hard, non-fatal `reads_unchanged` check, before validation
    and again under the commit lock. The runtime retries, and when nothing
    else failed the next attempt continues from its checkpoint
    (`continuing`, `crates/core/src/runtime/outcome.rs`;
    `continue_behavior`, `crates/core/src/agent.rs`).
  - A file the attempt *wrote* moved on. `unstaged_reads` leaves written
    files out (`crates/core/src/repository.rs`), so no check sees it
    before validation. The repository's own recheck of each change's
    `old_hash` refuses the commit with `RepoError::MergeConflict`
    (`FilesystemRepository::commit`, `InMemoryRepository`). The driver
    returns that as an error, not as a failed check. The runtime retries
    only `ValidationFailed { is_fatal: false }` (`handle_task_failure_as`),
    so the task goes to `Failed` at once (`fail_now`,
    `FailureKind::Commit`), and the attempt's checks are dropped (the
    `Err` arm of the workflow outcome removes `task_checks`).
- **Observed, 2026-11-19, with two throwaway tests (not committed).**
  - A `TransactionalWorkflowDriver` over an `InMemoryRepository` whose
    `src/lib.rs` changed after the worker's change was made from it
    printed `result = Err(Repository(MergeConflict { path: "src/lib.rs",
    details: "content changed since snapshot (expected 18c52a…, found
    2c4391…)" }))` and `file = Ok("someone else")`. Validation ran first.
  - A `Runtime` whose scripted workflow returned that error, for a task
    with `max_retries=3`, printed `max_retries=3 final=Failed`.
- **Who collides on a written file.** Two tasks never do: overlapping
  writable targets wait for each other
  ([scheduler](scheduler.md#overlapping-writes)), and a sub-task's change
  is staged into its parent's. What is left is a **chat turn's commit or
  undo** on a file a running task wrote (the common case: the user keeps
  chatting while the task the chat delegated runs) and an **edit outside
  the daemon** (an editor, `git checkout`).
- **The worker is told, but cannot repair it.** A chat commit's notice
  covers written files too: `stale_paths` uses `read_hash`, which keeps the
  base hash of a staged file. But a staged file reads back from the
  overlay, and its `old_hash` stays the version it first changed. A worker
  that heeds the notice still makes a change that cannot commit.
- **A retry from scratch is the only remedy even once it retries.**
  `Resumes::own` (`crates/application/src/agent/resumes.rs`) drops the
  checkpoint when a file the last attempt edited changed ("a file the last
  attempt edited changed; starting over").
- **No base bytes at the workflow.** `FileChange` carries the `old_hash`
  only. The overlay remembers the hashes of originals, not their bytes.
  The pin registry's pre-images (`crates/core/src/snapshot_pins.rs`) go only
  to overlays that have *not* staged the path, and are freed when the
  worker advances or ends. So nothing at the workflow holds the version
  the change was made from.
- **No merge code.** The workspace has no diff or merge library, and no
  three-way merge of its own.
- **How often.** Unknown. No benchmark scenario commits a chat edit during
  a task, and the recorded real-model runs used no chat turns meanwhile.

### Options

| Option | For | Against |
|---|---|---|
| R0. Keep: the task fails | Nothing to build | A whole attempt and its validation are lost, with retries left; the checks that passed vanish from `task status` |
| R1. A retryable check: a written file that moved on fails `writes_unchanged` (hard, not fatal), checked before validation like `reads_unchanged` and again under the commit lock | Small; uses the existing retry, budget, and no-progress rules; checks are kept; the build slot is not held for a change that cannot land | The retry starts over (the checkpoint is dropped), so a full attempt is spent again |
| R2. System three-way merge: base = the version the change was made from, ours = the staged bytes, theirs = the current file; when no hunk overlaps, the merged bytes go through the full validation again and commit against theirs | Deterministic and costs no model call; typical edits to different functions of one file land at once; a bad merge is caught by the same checks (and review, for high risk) as any change | Needs the base bytes kept, and a line-level three-way merge (a new dependency, or written here); a clean text merge can still be wrong where validation is thin (no tests) |
| R3. Continue with the new version: the next attempt continues its checkpoint with the conflicted files reset to the current version, and is shown the other side's change and its own | Handles overlapping hunks; far fewer model turns than starting over | Spends model turns; changes the checkpoint's start-over rule; the model may drop one side |
| R4. Ask the human | Human judgment on hard conflicts | Stops unattended runs; the completion gate already asks where risk calls for it |

Where the base bytes come from (for R2):

| Source | For | Against |
|---|---|---|
| B1. The overlay keeps the bytes of each file when it first stages it (it reads them then to compute `old_hash`) | Covers outside edits too; memory bounded by the files the task writes; no hook | Grows `WorkspaceRepository`; must survive a resumed attempt (the checkpoint keeps `old_hash`, not bytes) |
| B2. Extend the pin hook to staged paths | Reuses the registry | Daemon commits only (outside edits are missed); pre-images are freed when the worker ends, before the workflow runs |

### Recommended shape (R1, then R2 with B1)

1. **A conflict is a check, not an error.** Before validation the driver
   compares each written file's `old_hash` with the base (a created file
   must still be absent). On a mismatch it fails `writes_unchanged` (hard,
   not fatal), naming the files. Under the commit lock it rechecks reads
   only: the repository rechecks every written file under its own mutation
   lock, and the `MergeConflict` it returns (a change between the first
   check and the write) is mapped to the same check, after the checks the
   change passed. The
   runtime retries as for any check, under the existing retry, budget, and
   no-progress rules, and keeps the checks.
2. **Keep the base bytes.** The overlay keeps the bytes of each file it
   stages, as it first found them (B1), and hands them to the workflow
   with the change. Past a byte cap it keeps none and the file is not
   merged. A resumed attempt has none for files staged before the restart.
3. **Merge before failing.** On `writes_unchanged`, for each conflicted
   file with base bytes, the driver merges base, ours, and theirs by line.
   If every file merges with no overlapping hunk, the merged change
   replaces the proposal and goes through the full validation again, with
   `reads_unchanged` checked as before, and commits with theirs as
   `old_hash`. A passed soft check `rebased` names the files and the
   versions merged. If any file overlaps, has no base, or is not UTF-8,
   the attempt fails `writes_unchanged` as in step 1. One merge per
   attempt: a file that moves again during the merged change's validation
   fails the check (changed from "at most two" while building S3, so the
   completion gate never asks a human twice for one attempt). The workflow
   returns the merged changes with the commit, so the task's committed
   files, its `STALE` state, and other tasks' stale-read notices use the
   bytes that landed.
4. **Readers.** `task status`, the delegation report, and the clients
   already list checks by name; the new names need no change there. The
   runtime's no-progress stop (`no_progress`) ignores `writes_unchanged`,
   as it ignores `reads_unchanged`: someone else moved the file, so two in
   a row say nothing about the change getting closer (corrected while
   building S2).

R3 is deferred until a run shows overlapping merges are common. R4 stays
with the completion gate.

### Constraints

- No persisted format change: check names are strings in existing check
  lists, and the checkpoint is unchanged (a resumed attempt simply has no
  base bytes).
- No wire change: no new event. `CommitRejected` stays unpublished, since
  the checks carry the outcome and its `CommitId` names a commit that
  never happened.
- `crate::workflow::Proposed` (`koteli-core`) gains the base bytes: an
  additive change to an in-workspace API.
- The merge runs in `koteli-infrastructure` (the workflow driver) or as a
  pure function in `koteli-core`. Either way it does no I/O of its own and
  needs no provider.
- A three-way merge needs a diff. That is either a new production
  dependency (asked first; for example `diffy`, which has `merge`) or a
  line-level diff3 written in `koteli-core` with table-driven tests.
- `kotelid` runs on Linux and Windows: line endings are kept as each side
  has them, and a file whose sides disagree on line endings is not merged.

### Unknowns

- How often a chat turn or an outside edit lands on a running task's
  written file. S2's scratch-daemon check shows it can; only a real run
  with chat turns during a task can count it.
- How often a merge is clean for real edits. Two edits to one Rust
  function, or a reformat, overlap.
- What the second validation costs in the warm slot, against a retry's
  model calls plus a validation.
- Whether the human should be told about a system merge beyond the
  `rebased` check (for example in the chat's stale notice).

### Decisions (accepted 2026-11-19)

1. R1, then R2 with B1: "S2 then S3".
2. The line-level three-way merge is written here, in `koteli-core`, with
   table-driven tests; no new dependency.
3. Base bytes are kept for a staged file of at most 32 KiB (the worker's
   outline threshold); a larger file is not merged and fails
   `writes_unchanged` as in R1.

Build slices the recommendation implies:

| Slice | Observable acceptance |
|---|---|
| S2 (R1) | On a scratch daemon, a task whose target a chat turn (or an outside edit) changes while it runs ends its attempt with a failed `writes_unchanged` in `task status`, retries, and merges, instead of `Failed`; tests seen failing first; gate passes |
| S3 (R2, B1) | On a scratch daemon, the same race on a different function of the target merges with no retry: `rebased` is listed in `task status` and the file holds both edits; an overlapping edit still fails `writes_unchanged` and retries; tests seen failing first; gate passes |

## Transitive impact design

**Accepted by the user 2026-11-20 (I-044 S1, "accept"): recommendation C
with its cap, and the optional `via` field as a persisted and wire
addition. Built by S2 ([current behavior](#current-behavior)).** The Evidence
below describes the code before S2.
Whether a running task should also be told about a change that reaches a
file it read through another file, not only directly, how far that should
go, and what it costs. The recommendation is a bounded second hop, no
further, that adds one optional field to the dependency record.

### Evidence

- **Where the notice is made.** `Runtime::notify_stale_reads`
  (`crates/core/src/runtime/outcome.rs`) runs while the runtime handles a
  commit. It asks `BehaviorFactory::file_dependents` once for the changed
  paths, then, per running worker, `affected_reads` keeps the edges whose
  `path` the worker read unchanged and whose changed file it has not read at
  its committed version. The result is recorded on the running attempt and
  carried by `TaskStale` / `TaskStaleByChat` as `affected:
  Vec<ReadDependency>` (`crates/shared/src/event.rs`: `path`, `depends_on`,
  `line`; no `deny_unknown_fields`, so an added optional field is ignored by
  older readers).
- **What the graph answers.** The factory calls
  `CodeGraphService::file_dependents` (`crates/application/src/code_graph/dependents.rs`),
  which calls `IndexView::file_dependents` once per changed `.rs` file
  (`crates/semantic/src/index/modules.rs`). Each call scans every resolved
  use in the index (`all_uses`). `IndexView::dependents_of` answers a whole
  set of files in one such scan. Edges are `use` declarations and qualified
  paths; `mod` declarations are not edges, and a `use` through a `pub use`
  resolves to the defining file, so re-export hubs add no hop.
- **Measured fan-out** (2026-11-20, this repository at `a10ab51`, debug
  build): a temporary ignored test built the code graph of the repository
  (444 indexed `.rs` files, 1.6 s) and walked dependents level by level,
  with one `dependents_of` scan per level, from each of the 169 indexed
  `.rs` files changed in the last 300 non-merge commits. 27 have no
  dependents.

  | Reach of one changed file | median | p90 | max |
  |---|---|---|---|
  | 1 hop (today's notice) | 3 | 14 | 88 |
  | within 2 hops | 15 | 47 | 165 |
  | within 3 hops | 34 | 71 | 240 |
  | whole transitive closure | 68 | 143 | 272 (61% of the files) |

  The closure is reached after 5 levels at the median and 10 at most. One
  `dependents_of` scan took 108 ms at the median (936 scans, max 124 ms).
- **Where follow-on edits land.** In the 53 of those commits that changed
  two or more indexed `.rs` files (342 changed files), 248 changed files
  (73%) are direct dependents of another file the same commit changed, and
  14 (4%) are reachable only at two hops. From each changed file alone, its
  one-hop dependents numbered 1,986, of which 528 changed in the same commit
  (27%); the files first reached at the second hop numbered 4,412, of which
  479 changed (11%). A real chain usually changes its middle file too, which
  makes the far file a one-hop dependent of a changed file already. Example
  second-hop chains: `crates/core/src/re_evaluation.rs` ←
  `crates/application/src/daemon/tasks.rs` ← `apps/kotelid/src/http.rs`;
  `crates/shared/src/event.rs` ← `apps/cli/src/gateway/mod.rs` ←
  `apps/cli/src/commands/chat/mod.rs`.

### Options

| Option | Reach (median / p90) | For | Against |
|---|---|---|---|
| A. Whole closure | 68 / 143 files | Misses no chain | Tells most running tasks about most commits; 5 to 10 scans per commit while the runtime handles it |
| B. Depth 2, every second-hop file | 15 / 47 | Catches the 4% of follow-on edits at two hops | 11% of the files it reaches changed; more than triples how many files get notices |
| C. Depth 2, only where the middle file was not read | as B, then fewer | As B; a worker that read the middle file is told about it already, so the chain says nothing new | As B, but less noise |
| D. Depth 2 only through a middle file that passes the changed file's types on | smallest | Highest precision | Needs symbol- and type-level edges, a non-goal (deferred with symbol-level impact) |
| E. No second hop | 3 / 14 | No cost, no noise | Leaves the limit as it is |

### Recommendation: C, with a cap

1. The walk follows dependents to depth 2, no further, with one
   `dependents_of` scan per depth for all changed files together, instead
   of today's scan per changed file. The scans run only when some running
   worker has read anything.
2. A second-hop edge reaches a worker only when it read the far file
   unchanged, has not read the changed file at its committed version (as
   today), and did not read the middle file (it was told about that one
   directly).
3. `ReadDependency` gains `via: Option<String>`, the middle file, `None` for
   a direct edge, `#[serde(default, skip_serializing_if = "Option::is_none")]`;
   `line` stays the far file's first use of the middle file. Old records,
   events, and clients read as before; new records read by an older reader
   lose only `via`.
4. A notice lists direct edges first, then at most 5 second-hop edges by
   path, worded as weaker: "may also be affected: `c.rs` uses `b.rs` (line
   7), which uses `a.rs`". `task status` shows `affected: c.rs:7 uses b.rs →
   a.rs`.
5. Notices stay advice: a dependent read never fails `reads_unchanged`.

### Constraints

- The walk runs inside the commit's handling; it must stay at two scans,
  whatever the number of changed files.
- The index is read as it stands, not refreshed (a dependent's edge lives in
  its own, unchanged file).
- The `via` field is a persisted and wire addition (ask-first,
  [compatibility](../../.agents/rules/compatibility.md)); no migration guide,
  since nothing is renamed or removed.

### Unknowns

- Whether real workers act on a second-hop notice, or ignore it: the stub
  model of the live check always reads what it is told (UNVERIFIED with real
  models).
- The scan's time in a release build, and in a much larger repository
  (measured only here, in a debug build).
- Non-Rust files and type-driven dependencies stay unseen (non-goals).

### Live check (2026-11-20)

I-044 S3, through the [live delegation check](../../.agents/skills/live-check-delegation/SKILL.md)
on `dev` at `976013d8`: a scratch `kotelid` (scratch `HOME`, every profile on
the stub model) serving a scratch repository where `src/c.rs` uses `src/b.rs`
(line 2) and `src/b.rs` uses `src/a.rs`. A copy of the stub held the first
worker call that showed `src/c.rs` for 45 s. One driver script delegated
`TARGETS: src/c.rs` (task R, which read only `src/c.rs`), waited for the
hold, and delegated `TARGETS: src/a.rs` (task W). W wrote `src/a.rs` and
merged while R was held; R then wrote `src/c.rs` and merged. Both files end
with the stub's `// touched`; `src/b.rs` is unchanged.

R's stream in `koteli-cli ask`:

```text
⚠ Task task-01a1f6ae-ca1e-7b70-be2b-17210c4301c3 read files task task-01a1f6ae-cde4-7ee2-8924-c71af59e693d changed; may affect src/c.rs (uses src/b.rs at line 2, which uses src/a.rs)
```

The daemon log:

```text
INFO koteli_core::runtime::outcome: a commit made the task's reads stale task=task-01a1f6ae-ca1e-7b70-be2b-17210c4301c3 by=task task-01a1f6ae-cde4-7ee2-8924-c71af59e693d files=[] dependents=["src/c.rs"]
```

What R's worker received on its next model turn (the stub's log):

```text
Files you read may also be affected, through files you did not read: src/c.rs (uses src/b.rs at line 2, which uses src/a.rs). If your change relies on what those files take from the changed ones, read the changed files too.
```

`koteli-cli task status` for R, and its JSON `affected`:

```text
Attempt 1 | committed; agent 45.0s; workflow 11ms; affected: src/c.rs:2 uses src/b.rs → src/a.rs (changed by task task-01a1f6ae-cde4-7ee2-8924-c71af59e693d); stub 2 calls: 20 in, 10 out
[{"path": "src/c.rs", "depends_on": "src/a.rs", "line": 2, "via": "src/b.rs"}]
```

The daemon and the stub were stopped with SIGTERM; the scratch `daemon.json`
was removed, and `~/.koteli/daemon.json` was not written. Not seen: what a
real model does with the notice (the stub answers `done`).

### Build slices

| Slice | Observable acceptance |
|---|---|
| S2 | A running task that read a file two hops from a changed one gets the notice with the chain, and its attempt records `via`; one three hops away, one whose middle file it read, and the sixth second-hop edge do not; the walk makes two scans for a commit of several files; an old `ReadDependency` without `via` decodes; each test seen failing first; docs, the Impact Analysis row, and `CHANGELOG.md` updated; gate passes |
| S3 | Through the live delegation check, a delegated task is told about a commit that reaches its read file through a chain, recorded here with the notice and the `task status` line |

## Definition-level consistency design (I-056)

**Accepted by the user 2026-11-27 (I-056 S1), with every decision below; locks and the scheduler rule built (S2, [scheduler](scheduler.md#overlapping-writes)); rebase versions built (S3); consistency levels built (S4).**
Builds on the [Semantic World core](../semantic/semantic-world.md#what-exists-today)
(entities, world versions, the `entities` commit check).

### Evidence

- **The scheduler serializes by file.** A queued task whose targets overlap
  a running task's waits (`targets_overlap`), so two tasks on different
  functions of one file never run together.
- **What a task will change is unknown at dispatch.** A task names target
  files and a description; its definitions are known only once it writes.
- **A wrong guess is caught.** Since I-055 S4 a commit whose touched
  definition moved on is refused and retried, so finer locks risk a retry,
  never a lost edit.
- **Attempts do not say which world they read.** A rebase names files, not
  world versions.
- **One policy for moved files.** Every task merges a moved file unless a
  touched definition changed; nothing declares a stricter or looser policy.

### Recommended shape

1. **Semantic locks.** When a task is queued, the daemon reads its
   description for identifiers that name definitions in its target `.rs`
   files (`add`, `Calc::add`, `` `sub` ``); those definitions are its locks
   on that file. A target with no named definition (or not Rust) is locked
   whole, as today. Locks live in an in-memory registry
   (`SemanticLocks`), taken when the task is queued, released when it ends;
   nothing is persisted (a resumed task is locked again from its
   description).
2. **Scheduler conflicts.** Two tasks whose targets overlap conflict unless
   every overlapping file is locked by definitions on both sides and the
   sets are disjoint. The waiting task's `TaskBlocked` reason names the
   held definition (`rust:src/lib.rs::add#function held by task-…`).
   Ancestors and descendants still never wait on each other.
3. **Rebase across versions (MVCC).** Each attempt records the world version
   current when its worker starts (`AttemptTiming.world_version`, optional
   within record version 1). A commit's `rebased` check and its commit
   evidence name `read at world vM, landed at vN`; `task status` shows the
   attempt's versions.
4. **Consistency levels.** `[consistency] level` in `koteli.toml`:
   `causal` (default, today's behavior: merge unless a touched definition
   moved), `strong` (refuse any written file that moved on: the attempt
   retries on the current file), `eventual` (text merge only, no entity
   check). An agent profile may set `consistency` to override it for its
   tasks.

### Built: rebase versions (S3)

The runtime records the world version current when each attempt starts
(`AttemptTiming.world_version`, from the world service's in-memory
`WorldClock`, loaded from `world.jsonl` at start) and passes it with the
attempt's proposal. It is read again once the worker is built, after the
factory observed edits made outside koteli to the task's files, so an
attempt names the version holding the outside edit it read (I-082 F17). A merge of a moved file names both versions in its
`rebased` check: `(read at world v1, merged onto v2)` (only the current one
for an attempt without a version, nothing without a world), and the check
is kept as evidence. `TaskAttempt.world_version` carries it on the wire, and
`koteli-cli task status` ends the attempt's line with `read at world v1`.

### Built: consistency levels (S4)

`[consistency] level` in `koteli.toml` (`causal` by default) and an agent
profile's `consistency` (its tasks', over the project's; an unknown value is
ignored with a warning rather than failing the profiles' load, a change from
the plan agreed in review) decide a moved written file at commit:
`causal` merges it unless a touched definition moved (`entities`, I-055 S4);
`strong` never merges it, failing `writes_unchanged` with "At consistency
strong a moved file is never merged." so the attempt runs on the current
file; `eventual` merges it as text without the definition check, its
`rebased` check ending "at consistency eventual". The daemon logs its level
at start.

### Changes for the user to decide

- Config: `[consistency] level` and the profile key `consistency`.
- Persisted: optional `world_version` on an attempt's timing (record
  version 1; an older daemon ignores it).
- Behavior: two tasks on one file may run together when their named
  definitions differ.

### Decisions (accepted 2026-11-27)

1. Locks from definitions named in the description, whole-file otherwise,
   in memory only.
2. The scheduler conflict rule above.
3. `AttemptTiming.world_version` and versions in `rebased` and `task status`.
4. The three levels, project-wide with a profile override.

## Related documents

- [Scheduler](scheduler.md)
- [Semantic Consistency](../semantic/semantic-consistency.md) (Future)
- [Workflow](workflow.md)
- [Repository Model](repository-model.md)
- [Semantic indexing](../operations/semantic-indexing.md)
