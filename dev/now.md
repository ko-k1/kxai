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

I-004 (durable audit trail of security decisions) closed 2026-11-10 on its
exit criteria. S1 (T-085, the design) accepted with all four decisions; S2
(T-086, `SecurityDecision` events and `koteli-cli audit`) verified live
through a scratch daemon restart; feedback 2026-11-10: the user accepted S2.
Its deferred items (the tool-level decision points, longer retention than
the journal's, a per-task cap on repeated denials, tamper evidence, and
authenticated approver identity) stay in the
[Security Model](gaps.md#security-model-aspirational-docscoresecurity-modelmd)
audit-trail row.

## Overrides in force

None
