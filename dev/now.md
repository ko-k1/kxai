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

- **ID**: I-026
- **Status**: approved (2026-11-14, "approve")
- **Outcome**: a split delegated task that a model-provider outage failed is resumed like one that did not split. Today `run_coding_task` resumes a task an outage failed after 30, 60, and 60 s cooldowns, but only when it has no sub-tasks (`crates/application/src/daemon/chat/coding_task.rs:967-971`): "a split task's merged sub-tasks have landed, and resuming the coordinator would plan them again". That reason dates from 2026-11-03. Since I-012 S3 (#219, 2026-11-11) a split task's steps are staged and "a failed parent lands nothing" ([one commit per split task](../docs/core/adaptive-orchestration.md#one-commit-per-split-task-design)), so nothing has landed and a resume starts from the project as it was. The split task fails instead, and the chat is told to run `task retry`, which the chat model cannot run.
- **Why now**: a defect in the Partial class, with a stale reason that the docs repeat as fact ([provider outages](../docs/agents/conversational-agent.md#provider-outages): "a split task's merged sub-tasks have landed"). Seen on a real model: in I-024 S3's [recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2), none of the 4 split tasks was resumed after Mistral's 429s. That left I-024's re-plan and staged-work numbers unreadable; they feed two waiting decisions (S6, and keeping a parent's staged work across its retry). The tie-breakers favor it over the other Partial rows: it enables those numbers, has direct user value (a split task survives a transient rate limit), and its First Vertical Slice is clear. Design and Not Yet Documented: not actionable, as I-017 recorded; only the workflow and worker agent pages changed since I-025's recheck, and neither owns such a row.
- **Source gaps**: [Multi-provider routing](gaps.md#model-router) (Partial; it says nothing of resuming a task an outage failed). Owning pages: [conversational agent](../docs/agents/conversational-agent.md#provider-outages) and [one commit per split task](../docs/core/adaptive-orchestration.md#one-commit-per-split-task-design).
- **Scope**:
  - S1: `run_coding_task` resumes a split task an outage failed, with the same cooldowns, deadline, and report as a single task (`Resumed by the system after the model provider was unavailable once: task-… → task-…`). It resumes only when every failed step failed on the provider; a step that failed its checks would fail again, so such a task is not resumed. The resumed coordinator re-plans and runs its steps again, through `task retry`'s path. The code comment, the provider outages section, and the gaps row are corrected.
  - S2: a live check on a scratch daemon: a stub that answers 429 to one step's worker until the provider client gives up, then answers. The report, verbatim, names the resumed attempt, and both files land in one commit.
- **Non-goals**: keeping the passed steps' staged work across the resume (the first unknown of one commit per split task; it waits on the numbers this unblocks); provider rate limits and fallback configuration; resuming after a daemon restart (S7b's `task retry`); the token budget on large files.
- **Decisions to make**: none expected. The resume runs every step again; keeping passed steps' work is the deferred decision above. No new task state, event, or persisted field; the report line already exists.
- **First Vertical Slice**: S1: a split task whose step fails once on a provider-unavailable error is resumed and merges, the project holding nothing of the failed attempt in between; a split task whose step failed its checks is not resumed; a single task resumes as before.
- **Dependencies**: none.
- **Verification**: S1 by unit tests seen failing first (the split resume, the not-resumed check failure, the single task unchanged), the full gate, and Clippy on the newest stable. S2 by the live run's report, verbatim, and the scratch project's files and commit.
- **Feedback checkpoint**: after S2 (the live run).
- **Feedback**: I-026 approved 2026-11-14 ("approve"). After S1 (#272), the user merged and moved to S2 without comment. S2 evidenced the exit criteria live (T-134); the check-failure guard rests on S1's unit tests, not a live run. Closing awaits the user's word.
- **Exit criteria**: on a scratch daemon, a split task whose step a provider outage failed is resumed and lands its files in one commit, and the report names the resumed attempt; a split task whose step failed its checks is not resumed; the provider outages section, the code comment, and the gaps row are corrected; feedback recorded.
- **Deferred**: keeping passed steps' staged work across a resume; I-024's deferrals (re-plan and staged-work numbers, now measurable; trends across runs; threshold tuning; the TUI and GUI complexity display; one shared `allow_destructive` resolution; Podman); I-025's push-back rate on a real model.
- **Skipped candidates**:
  - Design and Not Yet Documented: as I-017 recorded them, rechecked 2026-11-14 (no owning page changed since I-025's recheck).
  - Partial: the token budget on large files (three I-024 S3 attempts went over 200,000 tokens; no design for reading part of a file, so a design-first Initiative; runner-up); how often a real model ignores I-025's push-back (a paid measurement, not a defect); the provider 429s themselves (fallback profiles exist; configuration); repository operations in a container, AO3 per-step roles, AO6 low-risk criteria, the rate-limit config key, the journal's failed-append counter, recovering an interrupted rollback, outside edits, and merge-conflict resolution, unchanged from earlier Initiatives.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A split task whose step fails once on a provider outage is resumed and merges, nothing of the failed attempt landed in between; a split task whose step failed its checks is not resumed; a single task resumes as before. Unit tests seen failing first; gate passes. | T-133 | done |
| S2 | Live on a scratch daemon, a stub answering 429 to one step until the client gives up: the report, verbatim, names the resumed attempt, and both files land in one commit. | T-134 | done |

## Last closed

I-025 (a delegated coding task whose workers changed no file is never
reported as a merged change) closed 2026-11-14 on the user's word. S1
(T-130, #267) designed it in
[workflow](../docs/core/workflow.md#an-attempt-that-wrote-no-file-design);
the user accepted a worker push-back and a soft workflow check, named
`files_written`. S2 (T-131, #268) built both: a worker whose model answers
with no file written is told once per attempt to write its targets, and an
empty change that is not a coordinator's fails `files_written` before
validation, retries with that feedback, and ends `RetryExhausted`, with the
chat's tool result an error. A task on the default `mock` provider now ends
this way (accepted by the user). S3 (T-132, #269) saw it live on a scratch
daemon: a prose-only worker's task was pushed back on all 4 attempts, ended
`RetryExhausted`, and committed nothing; a writing worker's task merged.
Feedback: the user closed it after S3. Deferred: how often a real small
model ignores the push-back (S3 shows the refusal, not the rate); a split
task not resumed after an outage (the next Partial candidate); the provider
rate limits; I-024's deferrals (re-plan and staged-work numbers, trends
across runs, threshold tuning, the TUI and GUI complexity display, one
shared `allow_destructive` resolution, Podman).

## Overrides in force

None
