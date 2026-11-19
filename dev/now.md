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

- **ID**: I-037
- **Status**: approved (by the user 2026-11-19: "approve")
- **Outcome**: a rollback (a chat `/undo`, a workspace rollback) stopped by a crash, a kill, or a power loss no longer keeps `kotelid` from starting; at the next start the daemon undoes it from its manifest, so the project is exactly as before the rollback, and logs what it restored. Today the leftover transaction directory stops startup until someone recovers the files by hand.
- **Why now**: the first pre-release Initiative ([release scope](gaps.md#release-scope)). No in-scope Design or Not Yet Documented row is actionable (skipped candidates below), so the work comes from the in-scope Partial rows, and this one is integrity and availability with an accepted design: [recovering an interrupted commit](../docs/core/repository-model.md#recovering-an-interrupted-commit-design) (I-013, option A) covers "a commit or rollback" and was built for commits only. The code is ready for it: `TransactionOperation` has only `Commit` (`crates/infrastructure/src/repository/filesystem/recovery.rs`), and `rollback` (`implementation.rs`) already backs up each affected path to `backup-<n>` before installing, as a commit does.
- **Source gaps**: [Authority protocol (AO4)](gaps.md#adaptive-orchestration) (Partial), its "recovering an interrupted rollback", kept in pre-release scope. Owning pages: [repository model](../docs/core/repository-model.md#recommended-shape-option-a); also stated in the [security model](../docs/core/security-model.md) and the [chat agent](../docs/agents/conversational-agent.md) limits.
- **Scope**:
  - S1 (code): `rollback` writes the manifest with operation `rollback` before its first install and the `done` marker after its last; `recover_interrupted` undoes an unfinished one per file (the design's step 3), refusing unchanged what it cannot prove. Resolves the design's "Rollback's half" unknown with tests. Updates the repository-model, security-model, and chat-agent text and the AO4 row.
  - S2 (live): seen on a scratch daemon, the way I-013 S2 saw commits.
- **Non-goals**: residue an older build left under a subdirectory; snapshot apply (no production caller); the per-turn open race (a separate fix in the design's unknowns); a client event or audit record for recovery (the accepted decision keeps it in the log); power-loss durability on Windows beyond what commits have.
- **Decisions to make**: none expected. The manifest gains the `rollback` operation the accepted design already names (a persisted format: the version stays 1 if an older daemon refuses an unknown operation, as the design requires; S1 confirms and asks if it does not).
- **First Vertical Slice**: S1: fault-injection tests stop a rollback at each step and recovery leaves the project byte-equal to before the rollback, or after it once `done` is written.
- **Dependencies**: none beyond the current code.
- **Verification**: tests seen failing first, focused `cargo test -p koteli-infrastructure`, the full gate; S2's scratch-daemon run with the commands and verbatim output.
- **Feedback checkpoint**: after S1, before the live run.
- **Exit criteria**: S1 and S2 done; the repository-model Status line no longer says an interrupted rollback is refused; the AO4 row and its release-scope line say what is built; feedback recorded.
- **Deferred**: the rest of the in-scope Partial rows, ranked below this one: rate limiting, audit retention and denial cap, the journal's failed-append counter and scan-free lookups, the commit events, Podman, and checking the three rows with no stated gap.
- **Skipped candidates**:
  - Design: Ordered plan steps (S6) waits on evidence of long coupled chains ([delivery slices](../docs/core/execution-runtime.md#delivery-slices)); Deadlock detection has no design on the [scheduler](../docs/core/scheduler.md) page, which already refuses dependency cycles at registration and exempts a task's family from write waits, so it gives no slice to build. Every other Design row is deferred past the official release.
  - Not Yet Documented: none.
  - Partial: keeping a parent's staged sub-task work across its retry waits on evidence (0 re-runs seen, [adaptive orchestration](../docs/core/adaptive-orchestration.md)); resuming from execution snapshots (R1) may be covered by task records and worker checkpoints (S7a, S7b) and needs a check first; the rest are ranked under Deferred.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | Fault-injection tests stop a rollback at each step; `recover_interrupted` leaves the project byte-equal to before the rollback (to after once `done` exists), a second run is a no-op, a file edited after the crash or a missing backup makes it refuse unchanged naming the path, and a commit manifest still recovers as before; each guard seen failing first; docs and the AO4 row updated; gate passes. | T-171 | in_progress |
| S2 | On a scratch daemon, `kotelid` killed during a chat `/undo` install restarts, logs the undone rollback with its restored paths, the files are as before the undo, and `/undo` then succeeds. | to create | pending |

## Last closed

I-036 (a commit conflict is resolved by the system, not retried from
scratch) closed 2026-11-19 on its exit criteria. The user approved it
("approve"); S1 (T-168, #328) found that a conflict on a file a task wrote
failed the task at once, with retries left and its checks dropped, and the
user accepted the design with "S2 then S3, write the merge here, 32 KiB
cap". S2 (T-169, #329) made that conflict the retryable `writes_unchanged`
check; S3 (T-170, #330) merges a change onto a written file that moved on
in other lines, validates the merge again, and commits it (`rebased`), and
fixed the merged task's committed files reading `STALE`. Each was seen on a
scratch daemon with an edit outside the daemon. Feedback: none; the user
closed it without feedback ("close I-036, no feedback"). Deferred: R3 (the
model reconciles overlapping edits) until a run shows overlaps are common;
the same race from a chat turn's commit, seen only in tests; how often the
race and clean merges happen with real models; I-035's deferrals, all
waiting on a paid run.

## Overrides in force

None
