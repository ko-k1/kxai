---
title: Verification Model
tags: [semantic-world, verification, evidence]
related: [evidence-graph.md, semantic-agent.md, ../core/workflow.md]
priority: recommended
reading_order: 15
---

# Verification Model

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

Verification converts observations and evidence into controlled semantic state transitions.

## Principle

```text
LLM assertion
    ≠
verified world fact
```

## Verification Paths

```text
Claim
 ├─ deterministic check
 ├─ test
 ├─ direct observation
 ├─ independent agent observation
 └─ external evidence
```

## Independent Verification

Multiple agents should not be considered independent merely because they are separate model calls.

Independence should be based on distinct evidence acquisition or validation paths where practical.

## Prover / Falsifier

```text
Prover → construct supporting evidence
Falsifier → search for contradictory evidence
Judge → evaluate evidence against explicit criteria
```

## Result States

```text
VERIFIED
PARTIAL
UNVERIFIED
UNKNOWN
CONFLICT
FAILED
STALE
```

## Summary

Verification is an evidence operation, not an opinion vote.

## What exists today

Deterministic verification of code changes is current: the
[validation pipeline](../core/workflow.md) builds, lints, and tests a
proposal before it can merge, and `koteli_core::verification` derives
`VERIFIED`, `PARTIAL`, `UNKNOWN` (a check ran out of time and gave no
verdict), `UNVERIFIED`, `CONFLICT` (a review finding the implementer
disputed, both sides quoting the change), or `FAILED` for each task from the
checks the runtime recorded ([adaptive orchestration](../core/adaptive-orchestration.md#what-exists-today)).
A high-risk change below `VERIFIED`, or one whose task scores 0.80 or more
([model router](../operations/model-router.md#above-080)), merges only when
a human approves it (the completion gate); the approval is recorded beside the checks and never
raises the state. A model's independent review of a high-risk change is
recorded the same way: it can fail a change only through an `unmet`
criterion that quotes a line of the change, and never raises the state.
There is no prover/falsifier arrangement and no verification state for
claims. A merged task whose committed file changed or is gone since its
commit, by anything, reads as `STALE` in `task status`, `task list`, and the
clients, with `verification_detail` saying what it earned and what changed
(`was VERIFIED; changed since: src/a.rs`); its earned state is unchanged
underneath, so the gate and the delegation report never see it
([design](#deriving-stale-conflict-and-unknown-design)).

## Deriving STALE, CONFLICT, and UNKNOWN (design)

**Accepted by the user 2026-11-18 (I-033 S1), with the four recommended decisions; `UNKNOWN` and the order built by I-033 S2, `CONFLICT` by S3, `STALE` by S4.**
The aim is a task state that stops saying `VERIFIED` once the evidence
behind it no longer holds. The system derives three more of the
[result states](#result-states) from facts it already records, or could
record.

### Evidence

- **Four states, weakest first.** `VerificationState` has `Failed`,
  `Unverified`, `Partial`, and `Verified`, in that order, so a split task
  takes the `min` of its parts (`crates/core/src/verification.rs:19`).
  `assess` derives the state from the latest attempt's recorded checks:
  any failed check gives `FAILED`, any skipped one `PARTIAL`, all passed
  `VERIFIED`, none `UNVERIFIED`. A passed gate, and a passed or skipped
  review, are ignored (`:91`).
- **A contested finding reads as `PARTIAL`.** The reviewer may rate a
  criterion unmet on a quoted line while the implementer disputes it on
  another quoted line. When both stand, the contest is recorded as a
  *skipped* `ReviewDispute` check (`crates/core/src/dispute.rs:339`). So
  two grounded, contradicting pieces of evidence show as plain `PARTIAL`.
- **A check that ran out of time reads like a disabled one.** A soft check
  stopped at its limit is skipped "…; not a verdict on the change", and
  its run is marked `timed_out`
  (`crates/infrastructure/src/validation.rs:292`;
  `CheckRun::timed_out`). A check turned off by configuration is also
  skipped, but without a run. Both give `PARTIAL`.
- **A merged task's state never changes.** When a task commits, the
  runtime knows each changed file's path and new content hash
  (`ChangedFile`, `crates/core/src/runtime/outcome.rs:15`;
  `handle_committed`, `:419`). It uses them only to tell *running* tasks
  that their reads went stale (`notify_stale_reads`). `CommitAccepted`
  carries no paths (`crates/shared/src/event.rs:165`). The task record
  keeps the checks and an optional plan, but not the files the task
  committed (`crates/core/src/execution/task_record.rs:24`, `:43`). A
  later commit, a chat edit, or an outside edit can rewrite every file a
  task was verified on, and `task status` still says `VERIFIED`.
- **Who reads the state.** The completion gate asks a human only below
  `VERIFIED` (`crates/core/src/completion_gate.rs:67`). The delegation
  report and `task status` / `task list` print the state
  (`crates/application/src/daemon/tasks.rs:438`). On the wire it is a
  string (`TaskSummary::verification`), which the CLI, TUI, and GUI show
  verbatim through `verification_label`
  (`apps/cli/src/commands/task/query.rs:54`,
  `apps/tui/src/view/tasks/detail.rs:116`, `apps/gui/src/views.rs:966`).
  So a new value is shown without a client change. Only the state is
  derived; nothing persists it.

### Options

| State | A: derive from what is recorded | B: record more | C: leave it out |
|---|---|---|---|
| `CONFLICT` | A `ReviewDispute` check in the latest attempt's checks | — | Contests stay `PARTIAL` |
| `UNKNOWN` | A skipped check whose run `timed_out` | A typed "no verdict" status on `ValidationResult` (a persisted and wire change) | Timeouts stay `PARTIAL` |
| `STALE` | — (the committed files are not recorded) | The task record keeps each committed file's path and hash (an optional field, as `plan` was added under I-021). `task status` compares them with the project's current content and says `STALE` when any differs or is gone | Merged states stay as earned |

### Recommended shape

1. **`CONFLICT` by A.** `assess` gives `CONFLICT` when the attempt
   recorded a `ReviewDispute` check and no check failed. The completion
   gate is unchanged: the contest was already below `VERIFIED`, and a
   high-risk one is already settled by a human.
2. **`UNKNOWN` by A.** A skipped check whose run timed out gives
   `UNKNOWN`, unless something weaker applies. Configured-off and
   unavailable checks stay `PARTIAL`. B would add a typed status no other
   reader needs.
3. **The order, weakest first:** `FAILED` < `CONFLICT` < `UNVERIFIED` <
   `UNKNOWN` < `PARTIAL` < `VERIFIED`. Contradicting evidence is closer to
   failure than missing evidence. A check that tried and could not tell
   says less than one that was knowingly not run, but more than no check
   at all.
4. **`STALE` by B, as an overlay.** Only a merged task can go stale, and
   the gate and the report read the state before or at the commit, so
   `STALE` never reaches them. `task status` and `task list` show `STALE`
   in place of the earned state, and the detail adds "was `VERIFIED`;
   changed since: `src/a.rs`". The earned state stays what `assess` says,
   so a split task's `weakest` and the report are unchanged. A file counts
   as changed whatever changed it: a later task, a chat turn, or an edit
   outside koteli. The verification was of that content, not of the file
   name.
5. **Clients unchanged.** They print the string they get.

Build slices, each with its own acceptance:

- **S2**: `UNKNOWN` and the new order. A scratch-daemon task whose `Tests`
  check hits its limit shows `UNKNOWN` in `task status`.
- **S3**: `CONFLICT`, seen in `task status` for a contested finding
  (scripted reviewer and implementer).
- **S4**: `STALE`. The task record's optional committed-files field (a
  persisted change, asked first), and the overlay in `task status` and
  `task list`. Seen on a scratch daemon after a second task or an outside
  edit rewrites the first task's file.

### Constraints

- No model judgment: each state follows from recorded checks or file
  hashes.
- `CONFLICT` and `UNKNOWN` change no wire or persisted shape: the state is
  a string, derived on demand.
- `STALE` adds one optional field to the task record. A record without it
  decodes as before, but an older daemon refuses a record that has it, as
  with `plan` ([compatibility](../../.agents/rules/compatibility.md)).
- Reading current hashes stays inside the project path policy, and bounded
  per task by the files it committed.

### Unknowns

- How long `task list` takes to hash the committed files of every listed
  merged task. S4 can bound it to tasks still in the cache, or hash only
  in `task status`.
- Whether a merged task should go stale when a file it only *depends on*
  changes, as stale reads do through the code graph's dependents. The
  recommendation counts only the files it committed. Dependents would
  mark most tasks stale after any shared change.
- How often contests and timeouts happen in real runs. No recorded run
  counted them.

### Decisions (accepted 2026-11-18)

1. `CONFLICT` from the `ReviewDispute` check (recommended), or leave it
   out.
2. `UNKNOWN` from a timed-out skipped check (recommended), a typed status
   (B), or leave it out.
3. The order `FAILED` < `CONFLICT` < `UNVERIFIED` < `UNKNOWN` < `PARTIAL` <
   `VERIFIED` (recommended), or another.
4. `STALE` as an overlay in `task status` and `task list` from recorded
   committed-file hashes (recommended, with its persisted field asked at
   S4). Alternatively, a ranked state, or leave it out.

## Related documents

- [Evidence Graph](evidence-graph.md)
- [Semantic Agent](semantic-agent.md)
- [Workflow](../core/workflow.md)
