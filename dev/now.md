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

I-020 (refusals in a client's workspace reach the audit trail) closed
2026-11-13 on the user's word. S1 (T-123) gave `WorkspaceService` the
daemon's event bus, so each workspace opened with `workspace.open` records
its enforcer's and file tools' refusals (`capability`, `project_path`)
with the task and agent; the security model and the Audit trail row no
longer say task workers' refusals go unrecorded (they already were).
Verified by unit tests seen failing first and live on a scratch daemon: a
raw TCP client's refused `workspace.call`s were listed by `koteli-cli
audit` and an allowed read added nothing; gate and Clippy on Rust 1.100.0
passed (#254). Feedback: the user closed it after S1. Deferred: a link
refusal over `workspace.call` is not run live; who may call
`workspace.open`; the I-014 design evidence that says only chat turns
record is left as history.

## Overrides in force

None
