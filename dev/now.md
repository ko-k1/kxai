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

I-003 (durable event journal) closed 2026-11-10 on its exit criteria. S1
(T-083, the design) accepted; S2 (T-084, a file journal behind
`EventJournal`) verified live through a scratch daemon restart; feedback
2026-11-10: the user accepted the revised design after S1 and accepted S2.
Its remaining items (a failed-append counter on `GET /metrics`, task lookups
without a scan, distributed journals) stay in the
[Event System](gaps.md#event-system-aspirational-docscoreevent-systemmd) gap
row; the audit trail's tamper evidence and approver identity stay in the
[Security Model](gaps.md#security-model-aspirational-docscoresecurity-modelmd)
audit-trail row; replaying runtime state stays out of scope.

## Overrides in force

None
