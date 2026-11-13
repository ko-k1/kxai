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

I-017 (recovery of commits staged outside the project root) closed
2026-11-13 on the user's word. S1 (T-115) designed it; the user accepted
all four decisions. S2 (T-116) added `FilesystemRepository::with_staging_root`:
every daemon chat turn stages at the project root and records in the
project's store, and start-up recovery also runs at the project root when
`repo_path` differs. S3 (T-117) made a daemon chat undo commit the same way,
so it leaves no `.koteli/store` in the project. Verified by unit tests seen
failing first and live on scratch daemons and homes: a planted crash under
the root's transaction directory for a `sub/` commit was undone and logged
at the next start, a turn from `sub/` then ran, and an undo sent to
`kotelid` left the project holding only its files. CI did not run on #239
or #240 (GitHub billing blocked the jobs); the local gate passed on the
merged tree. Feedback: "approve" after S1; the user closed it after S3.
Deferred: the other-filesystem refusal is unverified and absent on Windows;
residue older builds left under a subdirectory stays a named refusal;
stores older builds wrote under a subdirectory's hash are not cleaned up;
recovery at the project root when `repo_path` differs is not run live;
an interrupted rollback is still refused.

## Overrides in force

None
