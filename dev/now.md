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

I-006 (stable snapshot reads) closed 2026-11-10 on its exit criteria. S1
(T-089, the design) accepted with all four decisions; the user then kept S2
to task commits. S2 (T-090, a task worker reads one version of the project
per model turn, and is told which pinned files it read) verified live with a
commit landing inside a worker's turn; feedback 2026-11-10: the user accepted
S2. Its deferred items (chat-turn commits pinned and noticed, pins across a
whole attempt, rebase, and rule SI) stay in the
[Consistency Model](gaps.md#consistency-model-aspirational-docscoreconsistency-modelmd)
snapshot-isolation row.

## Overrides in force

None
