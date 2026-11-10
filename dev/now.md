---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-11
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

I-010 (HTTP connection bound) closed 2026-11-11 on its exit criteria. S1
(T-096) measured that hyper never closes an idle HTTP connection and that
300 of them exhausted a 256-descriptor `kotelid`, taking the TCP clients
down too. S2 (T-097): the HTTP listener keeps its own set of at most 64
connections that have not made an authenticated request and closes the
oldest at the cap; the connection metrics are labelled by listener.
Verified live under the same flood (62,846 connections in 20 s): HTTP,
`koteli-cli status`, the dashboard (by `curl` with its cookie), and an open
event stream kept answering at 77 to 79 descriptors; a real browser tab
during a flood was not run. Feedback 2026-11-11: the user approved. Deferred:
a config key, a per-connection request rate, and a cap on authenticated
connections, in the [Rate limiting](gaps.md#daemon-kotelid) row.

## Overrides in force

None
