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

I-041 (ask the delegating human mid-task) closed 2026-11-19 on its exit
criteria. The user approved it ("approve I-041"). S1 (T-181, #356)
designed it; the user accepted the recommendation ("confirmed
recommendation"): an `ask_human` worker tool over the delegating turn's
confirmation channel, 2 questions per task, 300 s each off the deadline,
and an optional per-attempt `questions` field as a persisted and wire
addition. S2 (T-182, #357) built it, with every client's attempt line
showing the questions. S3 (T-183, #358) saw it live: a stub worker asked,
a typed answer sent over `chat_agent.confirm` reached it, it wrote the
answer, and the task merged with the question, answer, and a 73 ms wait in
`task status` and both daemon log lines; a control through `ask --yes`
read `approved` and still merged. Feedback: none ("close, no feedback").
Deferred: a typed reply from the GUI, the dashboard, or `koteli-cli ask`
(they reach the no-answer path); sub-tasks two levels below the delegated
task; whether real models ask well, too often, or never (UNVERIFIED, the
stub always asks); the 300 s expiry seen live (covered offline); escalation
of the mode and more re-plans.

## Overrides in force

None
