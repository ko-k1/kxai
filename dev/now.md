---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-17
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

I-027 (a delegated task on a large target file no longer spends its token
budget re-sending it) closed 2026-11-17 on the user's word. S1 (T-135,
#284) measured with the real worker on koteli's files that every target
was preloaded whole and re-sent each turn, 62–92% of the billed tokens,
against 4–25% for re-sent tool results; the user accepted the
recommendation, an outline above 32 KiB
([design](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design)).
S2 (T-136, #285) built it in `worker::outline`: a target above 32 KiB is
preloaded as a numbered outline of its definitions, or its first 200
lines; S1's scenarios fell from 332,021 to 60,533 tokens and from 616,786
to 87,892. S3 (T-137) added a 165 KB target to the offline orchestration
benchmark: it merges at 21,519 worker input tokens, where preloaded whole
it overflowed the 32,000-token window, or billed 99,122 in a larger one.
Feedback: the user closed it after S3. Deferred: Option 2 (stubbing
superseded tool results) until a real run shows long read chains; whether
a real model reads before it edits, and finds a definition past a cut
outline (a paid replay of task set 2); keeping passed steps' staged work
across a resume; I-025's push-back rate on a real model; I-024's
deferrals (trends across runs, threshold tuning, the TUI and GUI
complexity display, one shared `allow_destructive` resolution, Podman).

## Overrides in force

None
