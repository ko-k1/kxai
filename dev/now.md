---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-14
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-025
- **Status**: approved (2026-11-14, "approve")
- **Outcome**: a delegated coding task whose workers changed no file is never reported as a merged change. Today an empty change goes all the way through: `commit()` returns `Ok` with nothing pending (`crates/core/src/repository.rs:838`), the task ends `Merged`, and the delegating chat is told "its change is committed" (`crates/application/src/daemon/chat/coding_task/report.rs:212`) and not to re-run the build to confirm it (`:371`), so it tells the user work was done that was never written.
- **Why now**: an integrity override. I-024 S3's [recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2) saw it on a real model: both of its merges were one model turn with no tool call, the worker wrote its change as prose, and the empty change was committed and reported merged `PARTIAL`. T-129 recorded it as out of scope; no gaps row tracks it. Design and Not Yet Documented: still not actionable. I-017's recheck stands; no page behind those rows changed since, and S3's numbers keep [S6](gaps.md#durable-execution-runtime) Future.
- **Source gaps**: [Commit proposal + merge](gaps.md#workflow-pipeline) (Partial); owning pages [workflow](../docs/core/workflow.md#runtime-outcome-and-retry) and [worker agent](../docs/agents/worker-agent.md#boundaries). The workflow docs say nothing about an empty change.
- **Scope**:
  - S1, design (no code), in the workflow page: evidence with code citations (where a write task's empty change is accepted, for a single worker and for a coordinator's children; what the report, verification, and `task stats` then say), options, constraints, unknowns, and a recommended build slice. Options to weigh, for example: an empty change from a task with write targets fails the attempt as an agent failure with retry feedback ("no file was written"); a distinct outcome for a task that found nothing to change; reporting only.
  - S2: build the accepted option.
  - S3: a live check: a scripted stub model that answers in prose with no tool call ([live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md)) is no longer reported merged.
- **Non-goals**: judging whether a non-empty change does what was asked (AO6, AO7); the provider rate limits and the split task not resumed after an outage (I-024 S3's other findings); the token budget on large files.
- **Decisions to make**: after S1, which option to build. A new `TaskState`, failure class, or report wording the chat relies on may be a wire or persisted change (ask-first).
- **First Vertical Slice**: S2: a delegated task whose scripted worker answers in prose and writes no file does not end `Merged`, and the delegating chat's tool result is not `Ok` and says no file was written; a task that writes its targets still merges as before.
- **Dependencies**: none.
- **Verification**: S1 by the docs checks and your review. S2 by unit tests seen failing first (single worker and coordinator child) and the full gate. S3 by the live run's report, verbatim.
- **Feedback checkpoint**: after S1 (the option), and after S2.
- **Feedback**: I-025 approved 2026-11-14 ("approve"). After S1, the user accepted A and B and left the check's name to the best fit, `files_written` ([decisions](../docs/core/workflow.md#decisions-accepted-2026-11-14)). During S2, the user accepted that a task delegated on the default `mock` provider now ends `RetryExhausted`: mock is prototype test behavior, not a wanted feature of today's koteli. After S2 (#268), the user merged and moved to S3 without further comment. S3 evidenced the exit criteria live (T-132); closing awaits the user's word.
- **Exit criteria**: on a scratch daemon, a prose-only worker's task is not reported merged and says why; a writing worker's task merges; workflow page and gaps row updated; feedback recorded.
- **Deferred**: from I-024: re-plan and staged-work numbers, trends across runs, threshold tuning; the TUI and GUI complexity display (I-021); one shared `allow_destructive` resolution (I-022); Podman.
- **Skipped candidates**:
  - Design and Not Yet Documented: as I-017 recorded them, rechecked 2026-11-14 (no owning page changed; S6 stays Future on I-024's numbers).
  - Partial: the provider 429s (fallback profiles exist; a configuration matter, not a defect) and a split task not resumed after an outage (real, but loses work rather than misreporting it; next candidate); I-024's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The workflow page holds a design for a write task's empty change: evidence with code citations, at least three options with trade-offs, constraints, unknowns, and a recommended build slice with observable acceptance. Docs checks pass; no code. | T-130 | done |
| S2 | A prose-only worker's task does not end `Merged` and its tool result says no file was written; a writing worker's task merges. Unit tests seen failing first; gate passes. | T-131 | done |
| S3 | Live on a scratch daemon with a stub model answering in prose: the delegation report, verbatim, is not a merge. | T-132 | done |

## Last closed

I-024 (the orchestration benchmark runs against a real model) closed
2026-11-14 on the user's word. S1 (T-127) designed it in
[adaptive orchestration](../docs/core/adaptive-orchestration.md#real-model-benchmark-design).
S2 (T-128, #263) runs task set 1 against a `~/.koteli` profile's real model
as an ignored test under a required dollar cap, refusing without a profile,
key, price, or budget. S3 (T-129, #264) replays six past koteli changes on
checkouts of their parents; the
[recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2)
on `ministral-3b-2512` (18 runs, $0.144 of $1.00) showed no long chains of
coupled steps: 14 of 18 plans were one coupled step, the 4 splits had 2
steps, none re-planned, so S6 stays Future. Feedback: the user closed it
after S3 without a rerun. Deferred: re-plan and staged-work-across-retry
numbers (51 of 64 attempts hit Mistral 429 rate limits), trends across
runs, threshold tuning; the TUI and GUI complexity display (I-021); one
shared `allow_destructive` resolution for the TUI and the CLI (I-022);
Podman.

## Overrides in force

None
