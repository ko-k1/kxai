---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-13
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

I-021 (a task's plan survives a daemon restart) closed 2026-11-13 on the
user's word. S1 (T-124) gave `TaskRecord` an optional `plan` in version 1
records (approved by the user), attached by `PlanKeepingStore` as the
runtime saves a record and restored into the `PlanLog` at start, so
`task status` and `task stats` show and count plans after a restart.
Verified by unit tests seen failing first and live on a scratch daemon
with the stub model: a three-target split showed the same plan,
complexity, and `Modes: 1 small-multi-agent` before and after a `kotelid`
restart, with no `plan not kept`; gate and Clippy on Rust 1.100.0 passed
(#256). Feedback: the user closed it after S1. Deferred: ordered plan
steps (S6), decided from the `task stats` numbers once they build up; the
TUI and GUI complexity display; a live downgrade check (an older daemon
refusing a record with a plan).

## Overrides in force

None
