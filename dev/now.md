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

None

## Last closed

I-040 (route a budgeted task down to a cheaper model) closed 2026-11-19 on
its exit criteria. The user approved it ("approve I-040"). S1 (T-178, #351)
designed routing by cost; the user accepted candidates A (declared tier and
own profiles, priced and cheaper), trigger 1 (the budget's cap on the
routed model is below the attempt's token limit), and `plan.routed` as an
optional persisted and wire field. S2 (T-179, #352) built it in
`charge_spend_budget`, shown in `task status`, `get_task`, the TUI and GUI
details, and the daemon log. S3 (T-180, #353) saw it live: with
`budget-usd = 0.25` on a $10-per-million `build` profile and a
$0.40-per-million `balanced` one, the task ran on `balanced` with 625,000
tokens instead of 25,000; without `balanced` it stayed on `build`.
Feedback: none ("close, no feedback"). Deferred: whether a cheaper model
with a full limit finishes more often than a capped dearer one, and how
often the dearest-price cap routes down an attempt that would have fit
(both UNVERIFIED, no real-model run had a budget bind); cost routing of
gateway and review calls; `Specialized`, re-routing within an attempt, and
spend-driven escalation.

## Overrides in force

None
