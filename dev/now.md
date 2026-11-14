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
