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

I-012 (one commit per split task) closed 2026-11-11 on its exit criteria.
S1 (T-099) designed it; the user chose option B with the three recommended
decisions. S2 (T-100): an implementer's `spawn_subtask` sub-tasks stage
their accepted change into its work and land with its one commit. S3
(T-101): a coordinator's steps stage too, and the coordinator proposes
them as its own change, so one validation, review, gate, and commit cover
the split task. Verified live against the stub model with real cargo
validation: a failing step or parent left the project unchanged with no
`CommitAccepted`; passing runs landed every file in one commit. Not run
live: a re-plan's joined step under staging, a parent resumed from a
checkpoint with staged files, and a second review or gate question at a
high-risk parent's commit. Feedback 2026-11-11: the user approved.
Deferred: keeping staged work across a parent's retry, and crash-atomic
commits, in the AO4 row.

## Overrides in force

None
