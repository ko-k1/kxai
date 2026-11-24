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

I-046 (finish ADR-0015 in every client) closed 2026-11-24 on its exit
criteria; at its S5 checkpoint the user approved without other feedback
("approve"). S1 (T-206): the TUI's session picker lists the daemon's
conversations, marked `awaiting you`, and opens one it never had. S2
(T-207): unattended mode shown and switched by `/unattended` in the TUI and
GUI and `koteli-cli ask --unattended` (`chat_agent.start` gained an optional
`unattended`). S3 (T-208): the TUI asks a worker's question in an answer
box, and `Ctrl+Q` quits while a prompt is open. S4 (T-209): automated
merge-gate and worker-question answers published as `PromptResolved`. S5
(T-210): seen live, a TUI opened a conversation `koteli-cli` left waiting and
answered its question in text; the task merged. Not built: remote access
(designed in [ADR-0015](../docs/adr/0015-daemon-owned-conversations.md)); the
GUI on screen is UNVERIFIED.

## Overrides in force

None.
