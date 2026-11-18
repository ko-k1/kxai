---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-19
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-036
- **Status**: approved (by the user 2026-11-19: "approve")
- **Outcome**: a task whose validated change conflicts at commit, because a file it changed or read moved on since it read it, is resolved by the system (rebased onto the new version and checked again, or re-planned against it) instead of spending a full retry from scratch; the task records which happened and why.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the work comes from the Partial class, where every row needs a design first; the user chose this one on 2026-11-19 over resuming from execution snapshots (R1) and CLI `allow_destructive` parity. It enables the most: parallel sub-tasks that touch nearby code, chat edits during a running task, and the [MVCC semantics with rebase](gaps.md#consistency-model) Design row all stop at the same place today. A commit whose original-content hash no longer matches fails with `RepoError::MergeConflict` (`FailureKind::Commit`), or a `reads_unchanged` check fails; either way the attempt is retried from its checkpoint and nothing merges the two versions ([consistency model](../docs/core/consistency-model.md#current-limits): "there is no automatic rebase").
- **Source gaps**: [Commit proposal + merge](gaps.md#workflow-pipeline) (Partial); informs [MVCC semantics with rebase](gaps.md#consistency-model) (Design). Owning pages: [workflow](../docs/core/workflow.md#commit-and-failure-handling) and [consistency model](../docs/core/consistency-model.md#future-design) ("re-observes, then rebases or replans; it does not retry blindly"). Code: the repository's hash recheck (`crates/infrastructure/src/repository/filesystem/implementation.rs`, `working_tree.rs`), `snapshot_pins.rs`, `FailureKind` (`crates/core/src/runtime/timing.rs`), `WorkflowDriver`.
- **Scope**:
  - S1 (design, docs only): a design section on the consistency-model page: where conflicts arise today (sibling sub-tasks, chat-turn commits and undo, outside edits) and how each ends now; options (three-way text merge of the worker's change onto the new base, then re-validation; handing the worker the new version and a diff for one more turn; re-planning; leaving it to retry), each with what it costs and risks (a clean text merge that breaks semantics, validation time, budget); what the system may decide alone and when it must ask; how the result is recorded (checks, `task status`, events such as the declared but unpublished `CommitRejected`); wire and persisted effects; unknowns; a recommendation and the build slices it implies. Reads the architecture, rust, and compatibility rules first.
  - S2 onward (code): the build slices S1's accepted recommendation names, queued when the user accepts it.
- **Non-goals**: semantic, symbol, or interface locks; world versions; consistency levels; resolving conflicts with edits made outside the daemon beyond what S1 decides; merging into a dirty git working tree.
- **Decisions to make**: none open. S1 accepted 2026-11-19: "S2 then S3, write the merge here, 32 KiB cap" ([decisions](../docs/core/consistency-model.md#decisions-accepted-2026-11-19)).
- **First Vertical Slice**: S1's design, reviewed by the user; the first build slice is then seen on a scratch daemon where two tasks change the same file and the second one's conflict is resolved, not retried.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: `check_docs.py` and `check_markdown_links.py`, every claim about today's behavior tied to a file and function. Build slices: tests seen failing first, focused `cargo test`, the full gate, and a scratch-daemon run with the commands and verbatim output.
- **Feedback checkpoint**: after S1, before any code; again after the first build slice.
- **Exit criteria**: S1 accepted; the build slices it queues done and each seen on a scratch daemon, or the user stops after S1 and that is recorded; the workflow and consistency-model pages and the gaps rows say what is built; feedback recorded.
- **Deferred**: resuming from execution snapshots (R1) and CLI `allow_destructive` parity (offered 2026-11-19, not chosen); I-035's deferrals, all waiting on a paid run.
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) still waits on evidence from a paid run (I-035 declined it). The rest are as I-017 recorded them and later Initiatives rechecked; since I-035's proposal only the adaptive-orchestration page changed (the benchmark scorecard), and it owns no Design row.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model; no consumer of priority).
  - Partial: R1 and CLI `allow_destructive` parity, offered with this one and not chosen; the rest as I-033 recorded them.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The consistency-model page has a design section for resolving commit conflicts: today's behavior per conflict source with code references, options with costs and risks, the decision boundary, recording, compatibility effects, unknowns, and a recommendation with build slices; doc checks pass; the user accepts, changes, or rejects it. | T-168 | done |
| S2 | On a scratch daemon, a task whose target a chat turn (or an outside edit) changes while it runs ends that attempt with a failed `writes_unchanged` in `task status`, keeps its checks, retries, and merges, instead of `Failed`; the check runs before validation; tests seen failing first; gate passes. | to create | pending |
| S3 | On a scratch daemon, the same race on a different function of the target merges with no retry (`rebased` in `task status`, both edits in the file); an overlapping edit, a file over 32 KiB, or a resumed attempt's file still fails `writes_unchanged` and retries; the line merge is written in `koteli-core` with table-driven tests seen failing first; gate passes. | to create | pending |

## Last closed

I-035 (a third recorded real-model run answers the deferred questions)
closed 2026-11-19 on its exit criteria, without the run. The user
approved it ("Approve"); S1 (T-167, #324) made the benchmark scorecard
count I-034's decisions (budget warnings, warned tasks that finished,
no-progress stops, budget refusals), seen in the offline table. For S2
the user picked profile `kilo` and a $1.00 cap, to run it themselves,
then declined the run for now: "skip this test, current own problem to
cant solve this now" (2026-11-19). S3 had nothing to record. Feedback:
the user accepted S1's scope and stopped before any spend. Deferred, all
still waiting on a paid run, which is ready to go with the command in
I-035's history (`KOTELI_BENCH_TASK_SET=2`, profile, cap, deadline 1800 s,
on a disk with room for the bench slot): whether a real worker acts on
the budget warning, how often real retries repeat a failure, AO8's
re-plan numbers, S6's evidence of long coupled chains, and whether
provider failures still hide the rest; whether delegating models write
I-032's criterion forms (the benchmark cannot tell); I-034's and earlier
deferrals as recorded at I-035's proposal.

## Overrides in force

None
