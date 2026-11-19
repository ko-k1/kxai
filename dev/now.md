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

- **ID**: I-039
- **Status**: proposed
- **Outcome**: a task's or agent's event history is read without parsing every journal segment, so a long task stays responsive however full the journal is; and every remaining in-scope row that waits on evidence, a request, or a host carries the class or deferral the user chose, so the pre-release scope holds only work that can be built.
- **Why now**: ranking the [release scope](gaps.md#release-scope) found one in-scope gap that can be worked without a user decision: the journal's "task lookups without a scan" ([Durable or distributed event journal](gaps.md#event-system)), which has no design. `FileEventJournal::events_for_task` and `events_for_agent` answer from the 4096-record cache only while it still holds the task's `TaskCreated`; otherwise `scan` parses every segment, up to the 256 MiB retention cap, with blocking file reads inside the async call (`crates/infrastructure/src/event_journal.rs:256`, `:417`). Production paths checked: the runtime looks up a running task's events about ten times (`crates/core/src/runtime/mod.rs`, for example `:1082`, `:2108`, `:3047`), and so do handoffs (`crates/core/src/handoff.rs:352`), the audit trail (`crates/core/src/audit.rs:101`), the completion approval (`crates/application/src/daemon/chat/coding_task/approval.rs:582`), worker repository tools (`crates/agents/src/repository_tools.rs:1722`), and `trace`/`log` (`crates/application/src/daemon/events.rs:116`). Streamed reasoning deltas are journaled, so one long task can push its own creation out of the cache, and from then on each of those lookups for it is a full scan. The local journals here are 8 to 40 KiB, so the cost at the cap is unmeasured; S1 measures it. The other in-scope rows each wait on something (skipped candidates below), which the pre-release cannot leave open.
- **Source gaps**: [Durable or distributed event journal](gaps.md#event-system) (Partial: task lookups without a scan); for S3, [Ordered plan steps (S6)](gaps.md#durable-execution-runtime), [Authority protocol (AO4)](gaps.md#adaptive-orchestration) (a parent's staged sub-task work across its retry), [Audit trail (security events)](gaps.md#security-model) (retention, the per-task denial cap), [Sandbox (container)](gaps.md#security-model) (Podman). Owning pages: [event system](../docs/core/event-system.md#durable-journal), [execution runtime](../docs/core/execution-runtime.md#delivery-slices), [adaptive orchestration](../docs/core/adaptive-orchestration.md), [security model](../docs/core/security-model.md).
- **Scope**:
  - S1 (design): in the event-system page, the evidence with code citations (callers, the cache-miss condition, blocking reads), the time one lookup takes on a synthetic journal at the 256 MiB cap, options (for example a per-segment task and agent index, an in-memory index of each task's segments built at open, moving the read off the async workers), constraints, unknowns, and a recommended build slice with observable acceptance.
  - S2 (code): build the accepted recommendation.
  - S3 (decide): for S6 (two recorded real-model runs: plans of at most 2 steps, 0 re-planned), staged work across a retry (no sub-task passed in either run, UNVERIFIED), audit retention and the denial cap (each designed to wait on a request or on denial loops showing), and Podman (not installed here), present the evidence and a proposed class or deferral; the user decides, and the ledger records it.
- **Non-goals**: distributed or shared journals (deferred); retention, cache size, or masking changes unless S1's design shows a need; building any S3 row the user keeps in scope (it becomes the next ranking's input).
- **Decisions to make**: S1's recommendation, by the user; an on-disk index would be a new persisted format (ask first, with its [compatibility](../.agents/rules/compatibility.md) story); S3's classes and deferrals, by the user.
- **First Vertical Slice**: S1: the design section lists the measured lookup time for a task whose creation left the cache on a synthetic full journal, and the recommendation names the number S2 must beat.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: the measurement's command and output verbatim, code citations; S2: a test seen failing first, the S1 measurement re-run before and after, focused tests, the full gate; S3: the user's decisions quoted in the ledger.
- **Feedback checkpoint**: after S1 (the design needs acceptance), and at S3, which needs the user's decisions.
- **Exit criteria**: S1 to S3 done; a task lookup on a full journal no longer parses every segment, measured; no in-scope row waits on evidence, a request, or a host without a recorded user decision; feedback recorded.
- **Deferred**: distributed or shared journals; a failed periodic sync left uncounted (a stated limit); whatever S3 keeps in scope, ranked by the next select-work.
- **Skipped candidates**:
  - Design: Ordered plan steps (S6) waits on evidence of long coupled chains ([delivery slices](../docs/core/execution-runtime.md#delivery-slices)), which two recorded runs did not show (taken into S3). Every other Design row is deferred by the release scope.
  - Not Yet Documented: Domain resource limits and Complex priority scoring, deferred by the user 2026-11-19.
  - Partial: a parent's staged sub-task work across its retry waits on real-model evidence; audit retention and the denial cap wait on a request or evidence; Podman needs a host with Podman (all taken into S3). The observability page's Future "Metrics Collection" list has no row, so it is not a gap. Every other in-scope Partial row's remaining parts are deferred by the release scope.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The [durable journal](../docs/core/event-system.md#durable-journal) page has a design section with code citations, the measured lookup time on a synthetic journal at the 256 MiB cap (command and output), options, constraints, unknowns, and a recommended S2 with observable acceptance; the user accepts it; `check_docs.py` and the link check pass. | to create | pending |
| S2 | The accepted recommendation is built: a test seen failing first; the S1 measurement re-run shows the lookup no longer parsing every segment; docs, the journal row, and `CHANGELOG.md` updated; gate passes. | to create | pending |
| S3 | S6, staged work across a retry, audit retention and the denial cap, and Podman each carry the class or deferral the user chose, quoted, in [`gaps.md`](gaps.md). | to create | pending |

## Last closed

I-038 (in-scope Partial rows say what the pre-release still needs) closed
2026-11-19 on its exit criteria. The user approved it ("approve I-038")
after deferring deadlock detection, domain resource limits, and complex
priority scoring past the official release. S1 (T-172, #340) put the
journal's failed appends on `GET /metrics`
(`koteli_journal_failed_appends_total`), seen moving 0 to 2 on a scratch
daemon with a blocked segment; a failed periodic sync stays uncounted, a
stated limit. S2 (T-173, #341) checked the three rows the release scope
left unchecked: Parallel execution and Prometheus/metrics endpoint are
Done, Structural memory was removed as a restatement of the Semantic
Analysis rows. S3 (T-174, #342) recorded the user's choices: Rate limiting
Done, commit events declared-only (Done), resuming from an execution
snapshot deferred. Feedback: none ("close I-038, no feedback"). Deferred:
task lookups without a segment scan (no design), Podman (no host here),
the rows waiting on real-model evidence (S6, a parent's staged work across
its retry) or on a request (audit retention, the denial cap), and the
observability page's Future "Metrics Collection" list, which no row tracks.

## Overrides in force

None
