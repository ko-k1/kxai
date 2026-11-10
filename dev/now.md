---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-10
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

I-005 (daemon throttling) closed 2026-11-10 on its exit criteria. S1
(T-087, the design) accepted with all four decisions; S2 (T-088, at most 64
TCP connections waiting to authenticate, the oldest evicted) verified live
against a flood under a 256-descriptor limit; feedback 2026-11-10: the user
accepted S2. Its deferred items (the same bound on HTTP connections, a
config key, a per-connection request rate, and a cap on authenticated
connections) stay in the
[Daemon](gaps.md#daemon-kotelid) rate-limiting row.

## Overrides in force

None
