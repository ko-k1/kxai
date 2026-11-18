---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-18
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

I-034 (a task failing without progress, or running out of budget, is
re-evaluated by the system) closed 2026-11-18 on its exit criteria. The
user approved it ("Approve"); S1 (T-163, #319) designed it and the user
accepted the recommendation unchanged ("P + B1 + B2", P ending as
`RetryExhausted` with text). The design found that a profile's `escalate`
chain already moves each rejected retry to a stronger model. S2 (T-164,
#320) stops retries when two attempts fail the same checks the same way
on one model; S3 (T-165, #321) tells a worker once at 80 % of its token
budget; S4 (T-166) refuses a retry the time or tokens left cannot cover.
No wire or persisted change. Each was seen on a scratch daemon, except
S4's time half (needs an attempt over 300 s; covered by a runtime test).
Feedback: after S1 the user accepted unchanged. Deferred: whether a real
model acts on S3's warning and how often real tasks repeat a failure
(both need a paid run); mode escalation, asking a human mid-task, and
more than one re-plan (not recommended, reasons in the design); a hard
check's failure is fatal and never retried, so P sees only soft
failures; I-033's and earlier deferrals as recorded at I-034's proposal.

## Overrides in force

None
