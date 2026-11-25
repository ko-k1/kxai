---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-24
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

I-051 (runtime robustness) closed 2026-11-25 on its exit criteria: delegated
work resumes after a daemon restart and tells its conversation (S2, T-231);
a provider outage suspends a task and tries again for up to 30 minutes (S3,
T-232); a merge gate no turn waits on is asked in the conversation's next
turn (S3b, T-233) or by `koteli-cli task approve` (T-234); coupled targets
run as ordered steps that build on earlier staged changes (S4 design T-235,
build T-236); and OCI isolation was seen under rootless Podman, with
repository operations kept on the host by the user's decision (S5, T-237).
[ADR-0017](../docs/adr/0017-interrupted-work-resumes.md) is Current. Rows
Done: execution snapshots, suspension mechanism, ordered plan steps,
container sandbox, sandbox (container). Still UNVERIFIED: ordered steps'
real-model success rate, the 30-minute limits live, and the TUI and GUI
reloading on a notice live.

## Overrides in force

None.
