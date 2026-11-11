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

- **ID**: I-011
- **Status**: approved (2026-11-11), with both recommended decisions: elevated-risk tasks with at least one criterion are reviewed, and a dispute the reviewer still grounds on an elevated-risk task stays a skipped `ReviewDispute` check (`PARTIAL`, both sides in the report) without asking a human
- **Outcome**: a delegated elevated-risk task that states acceptance criteria has them checked before it merges. The independent review (AO7) rates each criterion, as it already does for high-risk tasks. An unmet criterion that quotes a line of the change sends the change back to its implementer. The delegation report then shows the review's verdict instead of "The acceptance criteria were not checked by the system".
- **Why now**: no Design or Not Yet Documented gap is actionable (I-008's skipped candidates still hold; rechecked 2026-11-11), so the next class is Partial. The design says "a task is complete only when its acceptance criteria and required verification are satisfied" ([completion integrity](../docs/core/adaptive-orchestration.md#integrity-and-verification)). Today only high-risk tasks are reviewed (`crates/application/src/agent/reviewer.rs:395`), so an elevated-risk task (build files, CI, manifests) with criteria merges without anyone checking them. The mechanism exists, so the first slice needs no design round, no new dependency, and no schema change.
- **Source gaps**: [AO6 evidence-based completion](gaps.md#adaptive-orchestration-adr-0013) ("Missing: checking acceptance criteria") and [AO7](gaps.md#adaptive-orchestration-adr-0013); owning page [adaptive orchestration](../docs/core/adaptive-orchestration.md#what-exists-today).
- **Scope**: the review gate in `ReviewingPipeline` (`reviewer.rs`), its tests, the delegation report's criteria line (`daemon/chat/coding_task/report.rs`), one offline benchmark scenario (`orchestration_benchmark`), the AO6/AO7 text in the design page and gaps rows, and CHANGELOG.
- **Non-goals**: reviewing low-risk tasks; reviewing tasks without criteria; the completion gate for elevated-risk tasks; the review's added `[security]`/`[persisted format]` checks for elevated-risk tasks; a new verification state; specialist implementers.
- **Decisions to make**: (1) which tasks get the review: elevated-risk tasks with at least one criterion (recommended), or every task with criteria, which costs a model call on most delegations; (2) a dispute that the reviewer still grounds on an elevated-risk task: keep it as a skipped `ReviewDispute` check, so the task assesses `PARTIAL` and the report names both sides, without asking a human (recommended, since the completion gate stays high-risk only), or ask the delegating human as for high-risk.
- **First Vertical Slice**: S1, the gate widened, shown on the offline benchmark and in a scripted live delegation.
- **Dependencies**: none.
- **Verification**: focused tests that an elevated-risk task with criteria is reviewed, a low-risk one and one without criteria are not, and an unmet grounded criterion fails the attempt softly. A new benchmark scenario shows the elevated-risk task's review and retry. A [live delegation](../.agents/skills/live-check-delegation/SKILL.md) against the stub model shows the review's model call and the report's criteria line. Then the full gate.
- **Feedback checkpoint**: after S1, you delegate an edit to a build file or CI workflow with criteria (`koteli-cli ask`) and say whether the extra review is worth its cost and whether the report reads right.
- **Feedback**: S1 verified 2026-11-11; awaiting the user's feedback at the checkpoint.
- **Exit criteria**: S1 verified live, the design page and gaps rows updated, feedback recorded.
- **Skipped candidates**: as recorded for I-008 (Design and Not Yet Documented). Partial runners-up: outside edits (a file watcher, a new production dependency), merge conflict resolution (no design), a failed-append counter for the journal (low user value), and the rate-limiting leftovers (deferred by I-010).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A delegated elevated-risk task with criteria gets one independent review call before it merges; a criterion found unmet on a quoted line sends it back for another attempt; the report shows the review's verdict instead of "not checked by the system"; low-risk tasks and tasks without criteria make no review call. | T-098 | done |

## Last closed

I-010 (HTTP connection bound) closed 2026-11-11 on its exit criteria. S1
(T-096) measured that hyper never closes an idle HTTP connection and that
300 of them exhausted a 256-descriptor `kotelid`, taking the TCP clients
down too. S2 (T-097): the HTTP listener keeps its own set of at most 64
connections that have not made an authenticated request and closes the
oldest at the cap; the connection metrics are labelled by listener.
Verified live under the same flood (62,846 connections in 20 s): HTTP,
`koteli-cli status`, the dashboard (by `curl` with its cookie), and an open
event stream kept answering at 77 to 79 descriptors; a real browser tab
during a flood was not run. Feedback 2026-11-11: the user approved. Deferred:
a config key, a per-connection request rate, and a cap on authenticated
connections, in the [Rate limiting](gaps.md#daemon-kotelid) row.

## Overrides in force

None
