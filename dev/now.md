---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-24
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

I-050 (pre-release 0.2.0-rc.1) stopped by the user 2026-11-24 after S3: "these
still cant create tag, there are so many important feature left". S1 (T-227):
the [readiness audit](../.agents/plans/2026-11-24-pre-release-readiness.md).
S2 (T-228): the changelog regrouped into one section per kind with
highlights, the release runbook's rule against new headings, and the
migration-release test by `major.minor`. S3 (T-229, cancelled): the bump to
`0.2.0-rc.1` merged (#426) and was undone the same day; `dev` is `0.1.0`
again and no tag exists. The user took four deferred areas back into
pre-release scope ([release scope](gaps.md#release-scope)): semantic memory
and world, more agent roles, smarter routing and cost, and runtime
robustness.

## Overrides in force

None.
