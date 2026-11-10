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

I-007 (chat-turn commits) closed 2026-11-10 on its exit criteria. S1 (T-091,
a chat turn's commit under `kotelid` pins what it replaces into running task
workers and sends the stale-read notice, `TaskStaleByChat`) verified live;
the user chose pins plus an additive notice, and feedback 2026-11-10: the
user accepted S1. Deferred: chat undo pins, TUI/GUI task-detail rows for
chat stale reads, and the items I-006 left (pins across a whole attempt,
rebase, rule SI) in the
[Consistency Model](gaps.md#consistency-model-aspirational-docscoreconsistency-modelmd)
snapshot-isolation row.

## Overrides in force

None
