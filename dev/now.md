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

I-009 (chat undo pins) closed 2026-11-10 on its exit criteria. S1 (T-095,
a daemon chat undo, `chat_agent.undo`, commits through the same snapshot
pins as a chat turn, so running task workers keep reading what it reverted
until their next model turn and get `TaskStaleByChat` naming the
conversation; no schema change, user decision) verified live: the journal
showed the undo's `TaskStaleByChat` and `get_task` its `chat_stale`; the
mid-turn pinned read is unit-tested, and the TUI's `/undo` and the
`koteli-cli task status` text were not run live. Feedback 2026-11-10: the
user said the notice says enough without marking an undo. Deferred: edits
outside the daemon (a file watcher), pins across a whole attempt, rebase,
and TUI/GUI task-detail rows for chat stale reads, in the
[Consistency Model](gaps.md#consistency-model-aspirational-docscoreconsistency-modelmd)
snapshot-isolation row.

## Overrides in force

None
