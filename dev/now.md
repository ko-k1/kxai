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

I-026 (a split delegated task that a model-provider outage failed is
resumed like one that did not split) closed 2026-11-14 on the user's word.
`run_coding_task` had skipped split tasks because "a split task's merged
sub-tasks have landed", a reason from before I-012 S3 made a split task's
steps stage. S1 (T-133, #272) resumes a split task when every failed step
failed on the provider and every merged step staged its change; the
resumed coordinator re-plans from the project as it was. S2 (T-134, #273)
saw it live on a scratch daemon: a stub answered one step with 429 until
the provider client gave up, and after 30 s the resumption merged both
steps in one commit, each file changed once. Feedback: the user closed it
after S2. Deferred: keeping passed steps' staged work across a resume;
the token budget on large files (runner-up, design first); I-025's
push-back rate on a real model; I-024's deferrals (trends across runs,
threshold tuning, the TUI and GUI complexity display, one shared
`allow_destructive` resolution, Podman).

## Overrides in force

None
