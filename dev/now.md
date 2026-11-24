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

I-048 (consistency and polish) closed 2026-11-24 on its exit criteria; the
user picked the audit's items and moved on after each slice without other
feedback ("next"). S1 (T-217): the [consistency audit](../.agents/plans/2026-11-24-consistency-audit.md)
(12 items; M3 dropped by the user). S2 (T-218): one name, "conversation", in
every client; TUI `/stop`; bare `koteli-cli conversation` and `remote`;
shared slash descriptions; `ask --agent`. S3 (T-219): one sentence per event
from `koteli_protocol::wording` (a prompt settled elsewhere, an unreachable
daemon) and the JSON list shapes documented. S4 (T-220): the TUI's slash
commands listed and held by `check_docs.py`. S5 (T-221): every Current page
checked mechanically and the six oldest by hand; four drifted (compaction,
self-contained, architecture, and the TUI text moved in S4) and were fixed.
UNVERIFIED: the GUI on screen; pages after 2026-11-12 were not read line by
line beyond what `check_docs.py` holds.

## Overrides in force

None.
