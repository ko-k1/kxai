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

I-015 (statistics over recorded tasks) closed 2026-11-11 on the user's
word. The user approved it with "approve all", accepting S1's
recommendations in advance. S1 (T-106) designed `koteli-cli task stats`
over `task.list` (option A). S2 (T-107) built `koteli_protocol::TaskStats`
and the command, with text and JSON output. Verified by unit tests over a
single-file task, a split task with a coupled step, a re-planned split, a
parent that failed after a sub-task merged, and a retried task, and live:
after a single-file and a three-target delegation, `task stats` counted 2
top-level tasks (single, small-multi-agent) and one coordinator with 3
steps. Not run live: a parent failing after its sub-task passed and a
rejected-then-retried task (the stub model cannot produce them; unit tests
cover both). Found live: after a daemon restart, plans are gone, so the
split numbers count only tasks since the last start. Feedback 2026-11-11:
the user closed it. Deferred: keeping plans in the task record (a
persisted format change, ask-first), in the AO8 row.

## Overrides in force

None
