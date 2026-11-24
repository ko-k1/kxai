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

- **ID**: I-048
- **Status**: approved (by the user 2026-11-24, "approve")
- **Outcome**: the same operation looks and behaves the same in `koteli-cli`, the TUI, and the GUI (its name, options, messages, and outcome), and every `docs/` page labelled Current states shipped behavior, so a user who learns one client can use the others.
- **Why now**: the user chose it on 2026-11-24 ("Start consistency polish") when `now.md` was None: every row in [release scope](gaps.md#release-scope) is Done and every other row is deferred, so the [release plan](../docs/operations/release.md#release-milestones)'s next phase, consistency and polish, starts early (dev is at 1,714 commits, the phase was set for about 2,300). It runs as Initiatives the user approves, since consistency is not a gap class: a recorded override by the user.
- **Source gaps**: none (not a gap class); owning pages: [interaction model](../docs/agents/interaction-model.md) (CLI, TUI, GUI), [error handling](../docs/quality/error-handling.md), [release](../docs/operations/release.md#release-milestones), and each page the audit finds drifting.
- **Scope**:
  - S1 (audit, no code): one list of mismatches, each with where it shows, a proposed fix, and its compatibility cost (an alias for one release, a migration note, or none), in four areas: (a) names and options of the same operation across clients (conversations and sessions, unattended mode, remotes and `--daemon`, agent steering, `--output`); (b) user-facing messages for the same failure (daemon unavailable, token refused, turn failed, prompt answered elsewhere); (c) `koteli-cli` exit codes against the [exit contract](../.agents/rules/architecture.md); (d) Current `docs/` pages whose prose no longer matches the code, checked against the code, not against other docs. Saved in `.agents/plans/` with the user's pick per item.
  - S2 onward (build, set by S1): one slice per approved batch, each changing only what the user picked, with aliases where the compatibility rule asks for them.
- **Non-goals**: new features or systems; visual redesign of the TUI or GUI; the web dashboard beyond messages it shares with the API; reopening any deferred row.
- **Decisions to make**: which audit items to fix, and how (asked at S1's checkpoint); any rename of a CLI option, config key, or wire name is ask-first and needs an alias.
- **First Vertical Slice**: S1's audit, then the first approved batch.
- **Dependencies**: none beyond the current code.
- **Verification**: each fix seen where it shows (the CLI's output, the TUI in a pty, the GUI by model tests unless the user's display is used with their approval), tests seen failing first, docs checks, and the gate per slice.
- **Feedback checkpoint**: after S1 (the user picks what to fix), and after the first build slice.
- **Exit criteria**: every audit item the user approved (N1–N5, M1, M2, J1, D1, D2; M3 dropped) is fixed; a fresh pass over the four areas finds no new mismatch in the approved categories.
- **Deferred**: items the user leaves for the feedback phase after the pre-release.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | An audit in `.agents/plans/` lists each mismatch across the four areas with where it shows (command, key, screen, or page and line), a proposed fix, and its compatibility cost; the user picks per item; `check_agent_files.py` passes. | T-217 | done |
| S2 | Names ([audit](../.agents/plans/2026-11-24-consistency-audit.md) N1–N5): "conversation" in every user-facing text of the TUI and GUI (TUI `/conversations`, `/session(s)` kept as aliases); TUI `/stop`; bare `koteli-cli conversation` and `remote` list; one description per shared slash command; `ask --agent` with `--profile` kept as an alias; each seen where it shows, tests seen failing first; docs and `CHANGELOG.md`; gate passes. | to create | pending |
| S3 | Messages (M1, M2) and J1: one sentence for a prompt settled elsewhere in the CLI, TUI, and GUI; one wording per daemon-connection state, with remote-aware advice in the TUI and GUI; the interaction model says which CLI lists print an array and which NDJSON; gate passes. | to create | pending |
| S4 | D1: the interaction model lists the TUI's slash commands and aliases, and `check_docs.py` holds that list against `apps/tui/src/model/chat/input.rs`, seen failing on a missing entry; gate passes. | to create | pending |
| S5 | D2: each Current `docs/` page's claims checked against the code; every drift found fixed or listed with the user's pick; docs checks pass. | to create | pending |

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
