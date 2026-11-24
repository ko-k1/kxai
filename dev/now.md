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

- **ID**: I-047
- **Status**: approved (by the user 2026-11-24, "approve")
- **Outcome**: a user on another machine attaches a koteli client to their daemon over an authenticated, encrypted connection they opted into, works in its conversations as a local client does, and can see and revoke that client's access, while a daemon with no remote opt-in behaves exactly as today.
- **Why now**: the user chose it on 2026-11-24 when `now.md` was None and every Design, Not Yet Documented, and Partial row left was deferred past the release (2026-11-19): a recorded override by the user. They asked for a "secure remote session" on 2026-11-20 ([ADR-0015](../docs/adr/0015-daemon-owned-conversations.md) context), and ADR-0015 §9 "Remote-ready, not remote" lists what it would add: an opt-in TLS listener beside the loopback one, per-client tokens with expiry and revocation issued by a pairing command, a client label from the token on `UserMessage` and `PromptResolved`, and a cap on attached clients. None of it is built: the HTTP server binds `127.0.0.1` and requires a loopback `Host` (`apps/kotelid/src/http.rs`), and every client shares one per-start token in `~/.koteli/auth/<tcp-port>.token` ([ADR-0009](../docs/adr/0009-authenticated-daemon-clients.md), [security model](../docs/core/security-model.md#scope-and-trust-assumptions)).
- **Source gaps**: none in [`gaps.md`](gaps.md) (a user request; S1 adds a row); owning pages: [security model](../docs/core/security-model.md), [interaction model](../docs/agents/interaction-model.md), ADR-0009 and ADR-0015 (a new ADR if S1 changes ADR-0009's decision).
- **Scope**:
  - S1 (design): evidence from the code (listeners, the `authenticate` handshake, the token file, the HTTP `Host` check, `by_client` labels), options (an in-daemon TLS listener with a new dependency such as `rustls`; loopback only, reached through an SSH tunnel, with per-client tokens; others found), the threat model, the token store's persisted format, the pairing and revocation commands, the wire changes, and a recommended build order with observable acceptance per slice. Written as a design section and, if the decision supersedes part of ADR-0009, a new ADR.
  - S2 to S5 (build, as S1 decided in [ADR-0016](../docs/adr/0016-remote-daemon-clients.md)): per-client tokens with expiry and revocation and a pairing command; clients naming a remote daemon (`--daemon`, usable over `ssh -L`); the TLS listener opt-in with its client cap; the client label on `UserMessage` and `PromptResolved` in every client.
  - S6 (live): a client in a second network namespace or host attaches over the remote path, answers a waiting prompt, and is refused after its token is revoked; recorded in the owning page.
- **Non-goals**: the web dashboard over the remote path; several human users with separate identities or permissions; NAT traversal or a relay service; mobile clients.
- **Decisions to make** (asked at S1's checkpoint): the transport (in-daemon TLS or tunnel); any new production dependency (ask-first); the token store's persisted schema and the new RPCs and CLI commands (ask-first); whether loopback clients keep the per-start token.
- **First Vertical Slice**: S1's accepted design, then the first build slice it names: per-client tokens are expected first, since they are useful on loopback too and every remote option needs them.
- **Dependencies**: none beyond the current code; a second machine or network namespace for S5.
- **Verification**: tests seen failing first; a real daemon and `koteli-cli` across the remote path; a refused connection seen for an expired, revoked, and missing token; the TUI in a pty; the GUI by reducer tests (on screen UNVERIFIED unless the user's display is used with their approval); gate.
- **Feedback checkpoint**: after S1 (the design and every ask-first decision), and after the first build slice.
- **Exit criteria**: the build slices S1 accepts are done; seen live: a remote client attaches, works in a conversation, and is refused after revocation; a daemon without the opt-in listens on loopback only, as today.
- **Deferred**: the dashboard over the remote path; multi-user identities; anything S1 records as later.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The [security model](../docs/core/security-model.md) page has a remote-sessions design section (and an ADR if ADR-0009's decision changes) with code citations, a threat model, options, the persisted and wire changes, constraints, unknowns, and recommended build slices with observable acceptance; the user accepts it and each ask-first decision; `check_docs.py` and the link check pass. | T-211 | done |
| S2 | Per-client tokens ([ADR-0016](../docs/adr/0016-remote-daemon-clients.md) Decision 1): against a real daemon, `koteli-cli pair` prints a token, `koteli-cli status` with it succeeds and `koteli-cli clients` lists it with `last_used_at`; after `clients revoke`, or past a short `--expires`, the same command fails with `permission_denied` and an open `ask` with it is closed; a client token cannot call `client_token.*`; tests seen failing first; gate passes. | T-212 | done |
| S3 | Clients name a remote daemon (Decision 3): `koteli-cli --daemon <name> status` reaches a daemon through `ssh -L` or a port forward with its client token, from a directory with no project; a wrong token is refused; the TUI and GUI take `--daemon`; gate passes. | T-213 | done |
| S4 | The TLS listener (Decision 4): with `[remote] listen` set, a client in another network namespace attaches over TLS with the pinned fingerprint and runs `ask`; a changed certificate, the per-start token, and a client token past `max_clients` (distinct tokens, amended 2026-11-24) are refused; without the setting only the two loopback listeners exist; gate passes. | T-214 | done |
| S5 | Labels (Decision 5): a remote client's message and answer show its token's label in a second, local TUI on the same conversation, and in the GUI and `koteli-cli`; gate passes. | to create | pending |
| S6 | Live: a client on a second host or network namespace attaches over each built path, answers a waiting prompt, and is refused after revocation; recorded in the owning page. | to create | pending |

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
