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

- **ID**: I-038
- **Status**: approved (by the user 2026-11-19: "approve I-038")
- **Outcome**: every in-scope Partial row says truthfully what the pre-release still needs. A journal append that fails shows on `GET /metrics` as the accepted design says, instead of only in the log; the three rows the release scope marks "no missing part stated" are checked against the code and become Done or name what is missing; and the rows whose "Missing" lists name things their own designs decided against or later work replaced are brought to the user to reclassify or defer.
- **Why now**: ranking the [release scope](gaps.md#release-scope) found no in-scope row with a design, no wait on evidence, and no blocker except one: the journal's failed-append counter. The [durable journal design](../docs/core/event-system.md#durable-journal-design) (recommendation 1) says a failed append is logged, counted on `GET /metrics`, and retried; `FileEventJournal::failed_appends()` counts it (`crates/infrastructure/src/event_journal.rs:179`), but nothing outside its tests reads it, so the count never reaches `/metrics` (`apps/kotelid/src/metrics.rs`). Production path checked: every published event goes through `FileEventJournal::append` under `kotelid` (`crates/application/src/daemon/bootstrap.rs`). The other open rows each wait on something (skipped candidates below), so the pre-release needs the ledger to say which rows still have work.
- **Source gaps**: [Durable or distributed event journal](gaps.md#event-system) (Partial: its failed-append counter); [Parallel execution](gaps.md#scheduler), [Structural memory (tree-sitter)](gaps.md#memory), [Prometheus/metrics endpoint](gaps.md#observability) (the release scope's three rows to check); [Rate limiting](gaps.md#daemon-kotelid), [Commit proposal + merge](gaps.md#workflow-pipeline) (its unpublished events), [Execution snapshots and store](gaps.md#durable-execution-runtime) (rows to reconcile). Owning pages: [event system](../docs/core/event-system.md), [observability](../docs/operations/observability.md#metrics-endpoint), [scheduler](../docs/core/scheduler.md), [security model](../docs/core/security-model.md#daemon-throttling-design), [execution runtime](../docs/core/execution-runtime.md).
- **Scope**:
  - S1 (code): `GET /metrics` serves the journal's failed appends as a counter; the observability page, the event-system limits, and the journal row say so.
  - S2 (check): each of the three rows is held against its owning page and the code, with the evidence in its Reality: Done, or Partial naming what is missing.
  - S3 (reconcile): for Rate limiting (its design decided against a config key, a request rate, and an authenticated-connection cap), the commit events (`CommitRejected` kept unpublished by an accepted decision; `ChangeProposed` and `RollbackInitiated` declared only), and execution snapshots (resuming was built by worker checkpoints, S7b), present per row what the design decided and a proposed class or deferral; the user decides, and the ledger records it.
- **Non-goals**: task lookups without a segment scan (no design; the accepted design reads the segments); building any missing part S2 finds (it becomes the next ranking's input); Podman (not installed here); the rows that wait on evidence or a request.
- **Decisions to make**: S3's classes and deferrals, by the user. S1 adds a metric name, which is additive.
- **First Vertical Slice**: S1: on a scratch `kotelid` whose events directory stops accepting writes, an event is published and `curl` on `/metrics` shows the failed-append counter at 1 or more, where today it is absent.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: a metrics test seen failing first, focused tests, the full gate, and the scratch-daemon `curl` output verbatim; S2: each row's verdict cites code paths and a command run; S3: the user's decisions quoted in the ledger.
- **Feedback checkpoint**: after S1, and again at S3, which needs the user's decisions.
- **Exit criteria**: S1 to S3 done; no in-scope Partial row's "Missing" list names something its design decided against; the release scope no longer lists rows to check; feedback recorded.
- **Deferred**: whatever S2 finds missing, ranked by the next select-work; task lookups without a scan; Podman; the evidence-waiting rows below.
- **Skipped candidates**:
  - Design: Ordered plan steps (S6) waits on evidence of long coupled chains ([delivery slices](../docs/core/execution-runtime.md#delivery-slices)); Deadlock detection, deferred by the user 2026-11-19 (release scope). Every other Design row is deferred.
  - Not Yet Documented: Domain resource limits and Complex priority scoring, deferred by the user 2026-11-19: domains come from the deferred Domain Lead, and every daemon task is created with priority 100, no deadline, and no dependencies (`crates/application/src/daemon/tasks.rs`), with tasks created only by agents (ADR-0012), so scoring has no input.
  - Partial: keeping a parent's staged sub-task work across its retry waits on evidence ([adaptive orchestration](../docs/core/adaptive-orchestration.md), "stays deferred, with no numbers"); audit retention (option B, "when longer retention is asked for") and the per-task denial cap (a fallback "if" denial loops show) wait on a request or evidence ([security model](../docs/core/security-model.md)); Podman needs a host with Podman; the Model Router rows and the rest of the partial-deferral table are deferred.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | `GET /metrics` carries the journal's failed appends as a counter (a metrics test seen failing first); on a scratch `kotelid` whose events directory is made unwritable, publishing an event moves the counter to 1 or more in `curl` output; docs and the journal row updated; gate passes. | T-172 | done |
| S2 | Parallel execution, Structural memory (tree-sitter), and Prometheus/metrics endpoint each read Done, or Partial with what is missing, with the code paths and a command run cited; the release scope's "rows to check" paragraph is removed. | to create | pending |
| S3 | Rate limiting, Commit proposal + merge's events, and Execution snapshots and store each carry the class or deferral the user chose, quoted, and no "Missing" item that its design decided against. | to create | pending |

## Last closed

I-037 (an interrupted rollback is undone at daemon start) closed
2026-11-19 on S1, with S2 cancelled. The user approved it ("approve"); S1
(T-171, #335) made `FilesystemRepository::rollback` write the transaction
manifest and a `done` marker and made start-up recovery undo or keep an
interrupted one, with fault-injection tests and the gate. Preparing S2's
live run found the premise wrong: a daemon chat undo commits the reverted
files (I-017 S3) and was already recovered as a commit (I-013), a failed
chat turn or a workspace rollback only discards its overlay, and no daemon
path calls `rollback`. The proposal took "chat undo calls `rollback`" from
the I-013 design's Evidence, which describes the code before I-017. The
docs and changelog were corrected (#336); S1 guards future callers. The
user chose to close it over a live check of an undo's commit or reverting
S1 ("Close I-037"). Feedback: none beyond that choice. Deferred: a rollback
that replaces a directory (in the release scope's AO4 line).

## Overrides in force

None
