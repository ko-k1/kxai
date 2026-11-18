---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-18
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

I-032 (the system checks the acceptance criteria it can) closed
2026-11-18 on its exit criteria. S1 (T-155) designed it; the user
accepted the four recommended decisions ("accept"). S2 (T-156, #311) added
`test: <name>` and the soft `Criteria` check, S3 (T-157, #312) `file:`,
`no file:`, and `pub: <file>::<item>`, each seen met and unmet in
`task status` on a scratch daemon. S4 (T-158) leaves system-checked
criteria out of the independent review; its live sight is UNVERIFIED (the
stub cannot write an elevated-risk file or log a reviewer prompt), covered
by tests. S3 decided `file:` and `pub:` in the validation pipeline with an
injected Rust item reader instead of the design's wrapper pipeline, so
every outcome lands in one check. Feedback: after S1 the user said
"accept", with no change asked. Deferred: whether real delegating models
write the forms (no real run since; the design's first unknown); the
`UNKNOWN`, `CONFLICT`, and `STALE` states; criteria forms for non-Rust
projects beyond `file:`; I-031's deferrals (non-Rust targets' structure in
the score, the `Specialized` tier, CLI `allow_destructive` parity) and
I-029's and I-028's as I-030 recorded them.

## Overrides in force

None
