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

I-047 (secure remote sessions) closed 2026-11-24 on its exit criteria; the
user accepted every S1 decision and moved on after each slice without other
feedback ("next", "approve go ahead"). S1 (T-211): the remote sessions design
and [ADR-0016](../docs/adr/0016-remote-daemon-clients.md). S2 (T-212):
client tokens (`koteli-cli pair`, `koteli-cli clients`, `client_token.*`).
S3 (T-213): `koteli-cli remote` and `--daemon` / `KOTELI_DAEMON` in every
client, turns naming a project-relative root. S4 (T-214): the `[remote]` TLS
listener with pinned certificates; `max_clients` amended by the user to count
distinct tokens. S5 (T-215): the TUI names the client on messages and settled
prompts. S6 (T-216): seen live from a client in its own network namespace
over TLS and `ssh -L`, answering a waiting prompt and refused after
revocation. Not built: the dashboard over the remote path and multi-user
identities (non-goals); a physically separate host and the GUI on screen are
UNVERIFIED.

## Overrides in force

None.
