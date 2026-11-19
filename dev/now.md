---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-19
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

I-037 (an interrupted rollback is undone at daemon start) closed
2026-11-19 on S1, with S2 cancelled. The user approved it ("approve"); S1
(T-171, #335) made `FilesystemRepository::rollback` write the transaction
manifest and a `done` marker and made start-up recovery undo or keep an
interrupted one, with fault-injection tests and the gate. Preparing S2's
live run found the premise wrong: a daemon chat undo commits the reverted
files (I-017 S3) and was already recovered as a commit (I-013), a failed
chat turn or a workspace rollback only discards its overlay, and no daemon
path calls `rollback`. The proposal took "chat undo calls `rollback`" from
the I-013 design's Evidence, which describes the code before I-017. The
docs and changelog were corrected (#336); S1 guards future callers. The
user chose to close it over a live check of an undo's commit or reverting
S1 ("Close I-037"). Feedback: none beyond that choice. Deferred: a rollback
that replaces a directory (in the release scope's AO4 line).

## Overrides in force

None
