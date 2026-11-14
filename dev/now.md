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

None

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
