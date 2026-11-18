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

I-036 (a commit conflict is resolved by the system, not retried from
scratch) closed 2026-11-19 on its exit criteria. The user approved it
("approve"); S1 (T-168, #328) found that a conflict on a file a task wrote
failed the task at once, with retries left and its checks dropped, and the
user accepted the design with "S2 then S3, write the merge here, 32 KiB
cap". S2 (T-169, #329) made that conflict the retryable `writes_unchanged`
check; S3 (T-170, #330) merges a change onto a written file that moved on
in other lines, validates the merge again, and commits it (`rebased`), and
fixed the merged task's committed files reading `STALE`. Each was seen on a
scratch daemon with an edit outside the daemon. Feedback: none; the user
closed it without feedback ("close I-036, no feedback"). Deferred: R3 (the
model reconciles overlapping edits) until a run shows overlaps are common;
the same race from a chat turn's commit, seen only in tests; how often the
race and clean merges happen with real models; I-035's deferrals, all
waiting on a paid run.

## Overrides in force

None
