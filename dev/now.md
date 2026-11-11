---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-11
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-013
- **Status**: approved (2026-11-11)
- **Outcome**: a commit interrupted by a crash or kill no longer leaves the project half-written and locked. Today a filesystem commit installs files one by one; a process or machine stop in between leaves some new files installed, originals parked under `.koteli/store/transactions/<id>`, and the next repository open refuses with `InterruptedTransaction` until an operator recovers by hand ([repository model](../docs/core/repository-model.md)). The first slice writes the design for recovering on open; later slices build it.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-008's skipped candidates still hold, rechecked 2026-11-11; ordered plan steps still waits on evidence). Among Partial gaps this is the one with an integrity cost, and I-012 widened it: a split task now lands every step's files in one commit, so the crash window covers more files. It is the AO4 row's "crash-atomic commits", deferred by I-012. No page designs the recovery (the security model says "No automatic transaction-manifest replay is implemented yet"), so the first slice is design, with no production code.
- **Source gaps**: [AO4 authority protocol](gaps.md#adaptive-orchestration-adr-0013) ("crash-atomic commits"); owning page [repository model](../docs/core/repository-model.md), with the [security model](../docs/core/security-model.md) and [consistency model](../docs/core/consistency-model.md).
- **Scope**: S1, design only, in the repository model page: evidence (commit, rollback, and snapshot apply steps in `crates/infrastructure/src/repository/`, what a stop at each step leaves, how `kotelid` and the CLI react to `InterruptedTransaction` today), options (a manifest written before install and rolled back on open; rolled forward on open; refuse as today but with a `koteli-cli` recovery command), constraints (fsync ordering, symlinks, files changed outside after the crash, the recorded tree and snapshot store), unknowns, and a recommended build slice with observable acceptance; the gaps row.
- **Non-goals**: keeping a parent's staged sub-task work across its retry; resuming the interrupted task itself (S7b owns resume); merge conflict resolution; any code in S1.
- **Decisions to make**: after S1, which option to build; the manifest is a persisted format, so its shape needs your approval (ask-first).
- **First Vertical Slice**: S1, the design with a recommended option and the build slice's acceptance.
- **Dependencies**: none.
- **Verification**: `python scripts/check_markdown_links.py`; the design cites code lines for each claim about today's behavior.
- **Feedback checkpoint**: after S1, you choose the option to build.
- **Feedback**: 2026-11-11, after S1: the user accepted option A, the manifest shape, and log-only announcement.
- **Exit criteria**: a commit stopped between two file installs (fault injection, and a killed `kotelid` shown live) leaves, after the next start, the project either fully before or fully after the change, with the daemon serving it and the recovery logged; design page and gaps row updated; feedback recorded.
- **Skipped candidates**: I-008's Design and Not Yet Documented candidates, as recorded there. Partial runners-up: keeping a parent's staged work across its retry (cost, not integrity), chat stale reads in the TUI and GUI task details (clear, small user value), the audit record for a link escape (narrow), outside edits (a file watcher needs a new production dependency), merge conflict resolution (no design), runtime mode escalation (AO6c, prose only), routing by cost (no design), a failed-append counter and journal task lookups without a scan (low user value), and the rate-limiting leftovers (deferred by I-010).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The repository model page holds a design for recovering an interrupted commit: today's behavior per commit step with code citations, at least three options with trade-offs, unknowns, and a recommended build slice with observable acceptance. | T-102 | done |
| S2 | Fault-injection tests stop a commit after each step and `recover_interrupted` leaves the project byte-equal to before (or, with `done`, to after); a second run is a no-op; a file edited after the crash makes it refuse unchanged. Live: a scratch `kotelid` starts on a manifest-backed residue from a commit stopped mid-install, logs the recovery, `git status` shows the original tree, and a delegated task then commits. | to create | pending |

## Last closed

I-012 (one commit per split task) closed 2026-11-11 on its exit criteria.
S1 (T-099) designed it; the user chose option B with the three recommended
decisions. S2 (T-100): an implementer's `spawn_subtask` sub-tasks stage
their accepted change into its work and land with its one commit. S3
(T-101): a coordinator's steps stage too, and the coordinator proposes
them as its own change, so one validation, review, gate, and commit cover
the split task. Verified live against the stub model with real cargo
validation: a failing step or parent left the project unchanged with no
`CommitAccepted`; passing runs landed every file in one commit. Not run
live: a re-plan's joined step under staging, a parent resumed from a
checkpoint with staged files, and a second review or gate question at a
high-risk parent's commit. Feedback 2026-11-11: the user approved.
Deferred: keeping staged work across a parent's retry, and crash-atomic
commits, in the AO4 row.

## Overrides in force

None
