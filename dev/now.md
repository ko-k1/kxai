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

I-008 (audit tool-level points) closed 2026-11-10 on its exit criteria. A
daemon chat turn's refusals are now recorded as `SecurityDecision` events:
a command the shell policy refuses (`shell_policy`, S1, T-092), a value an
operator command tool refuses (`command_value`, S2, T-093), and an
agent-supplied path a file tool or `bash` workdir refuses (`project_path`,
S3, T-094). Each was verified live in a scratch `kotelid`, and the daemon's
event replay that `koteli-cli audit` reads returned all three denials with
their session, subject, and reason and no refused value; the CLI's text
listing itself was not run live (unit-tested). Feedback 2026-11-10: the
user said the records say enough without the values. Deferred: retention
longer than the journal's, a per-task cap on repeated denials, tamper
evidence, authenticated approver identity, and recording link escapes
through file tools, in the
[Audit trail](gaps.md#security-model-aspirational-docscoresecurity-modelmd)
row.

## Overrides in force

None
