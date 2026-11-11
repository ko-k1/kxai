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
workers, held against task commits, chat-turn commits, and chat undo; Future
semantic design
([stable snapshot reads design](#stable-snapshot-reads-design))** as of
2026-11-10.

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

A chat turn's overlay commits its own staged changes. Each change is based on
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
- dependents are one hop of the Rust module graph, at file level, from the
  index as it stands when the commit lands (it is not refreshed first):
  files that depend through another file, through traits or macros, or that
  are not Rust, and an index not built yet, give no notice;
- an edit outside the daemon can land between the last read check and a
  task's commit, and so can a chat turn's commit or undo: it pins, but does
  not take the workflow's commit lock;
- a chat turn's change is checked against the last version the turn read, not
  the version its model reasoned from: a later read moves that version
  forward;
- there is no automatic rebase;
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

## Related documents

- [Scheduler](scheduler.md)
- [Semantic Consistency](../semantic/semantic-consistency.md) (Future)
- [Workflow](workflow.md)
- [Repository Model](repository-model.md)
- [Semantic indexing](../operations/semantic-indexing.md)
