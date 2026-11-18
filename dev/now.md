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

I-033 (a task's verification state says when its evidence is stale,
conflicting, or unknown) closed 2026-11-18 on its exit criteria. The user
approved it in advance ("approve next"); S1 (T-159) designed it and the
user accepted the four recommended decisions ("accept your
recommendation"). S2 (T-160, #316) added `UNKNOWN` for a check that ran
out of time, S3 (T-161, #317) `CONFLICT` for a contested review finding,
S4 (T-162) `STALE` for a merged task whose committed file changed since,
from the files and hashes its record now keeps (optional `committed`
field and optional `verification_detail` wire field, both approved
2026-11-18). Each was seen in `task status` on a scratch daemon; the GUI
detail is UNVERIFIED (no window here). Feedback: after S1 the user
accepted unchanged. Deferred: staleness through code-graph dependents;
re-evaluation triggers from progress or budget; records written before
S4 carry no committed files, so those tasks never go stale; I-032's
deferrals (whether real models write the criterion forms) and earlier
ones as recorded at I-032.

## Overrides in force

None
