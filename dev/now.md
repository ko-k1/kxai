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

I-039 (journal task lookups without a scan) closed 2026-11-19 on its exit
criteria. The user approved it ("approve I-039"). S1 (T-175, #346)
designed the lookup and measured 1.24 s per missed lookup on a 250 MiB
journal. S2 (T-176, #347) made `FileEventJournal` remember each task's and
agent's creation cursor and read only the segments from it, off the async
workers: a task created three segments before the newest dropped from
1.242 s to 148 ms; a task whose span is every segment, or one from before a
restart, still reads every segment. S3 (T-177, #348) recorded the user's
deferrals past the official release: Ordered plan steps (S6), a parent's
staged sub-task work across its retry, audit retention and the per-task
denial cap, and Podman. Feedback: none ("close I-039, no feedback").
Deferred: distributed or shared journals, a failed periodic sync left
uncounted (a stated limit), and a live delegation whose root task's
creation left the cache (UNVERIFIED).

## Overrides in force

None
