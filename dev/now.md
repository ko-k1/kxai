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

- **ID**: I-005
- **Status**: approved (2026-11-10)
- **Outcome**: a design, accepted by the user, for throttling at the daemon's TCP and HTTP boundaries: what is limited (connections waiting to authenticate, open connections per listener, request rate per authenticated connection or per method), what a limited client sees, where limits are configured, and how they show on `GET /metrics`. Then a first slice that builds the limit the design ranks first, so a flood of local connections cannot exhaust the daemon.
- **Why now**: no Design-class gap is actionable (skipped candidates below), so the next class is Not Yet Documented. Of its three rows only rate limiting has a boundary and a present risk: `serve_tcp` spawns a task for every accepted connection with no cap, and HTTP has none either. The token boundary itself is already hardened (one answer and a deadline for an unauthenticated peer, a constant-time comparison, a random token), so the gap is resource exhaustion, not guessing. Domain resource limits need a domain model that does not exist, and priority scoring has no consumer: every delegated task is submitted at priority 100.
- **Source gaps**: [Rate limiting](gaps.md#daemon-kotelid); owning page [security model](../docs/core/security-model.md#scope-and-trust-assumptions) (the daemon-client boundary), which names no limit.
- **Scope**: S1 researches and writes the design (evidence: connection and request handling, what a burst costs, what clients do on refusal; options; constraints; unknowns) with no production code. S2 builds the first limit from that design, if you accept it.
- **Non-goals**: limits on model providers (their own rate limits already fall back), remote or multi-user access, per-user quotas, and changing authentication.
- **Key decisions the design will put to you**: which limits come first (a cap on connections waiting to authenticate, a cap on open connections, a per-connection request rate, or limits on expensive methods such as starting a chat turn); whether a limited TCP client is refused at accept or answered with an error code its client can retry; defaults and whether they are configurable (a config key); and whether a refused request is an audit-trail decision.
- **First Vertical Slice**: S1.
- **Dependencies**: S1 none. S2 may need a new error code (a wire change) or a config key, both under the compatibility rule; no new dependency is expected.
- **Verification**: S1, the design page with links that pass the checks and your acceptance. S2, a scratch daemon flooded with local connections past the limit still answers an authenticated `koteli-cli status`, and `GET /metrics` counts the refusals.
- **Feedback checkpoint**: after S1, you accept, change, or drop the design before any code. Status: 2026-11-10 the user accepted all four decisions as written.
- **Exit criteria**: the design accepted, S2 verified where it happens, and feedback recorded.
- **Plan**: S1 is the design itself, in [security model](../docs/core/security-model.md#daemon-throttling-design); S2 in [waiting connections](../.agents/plans/2026-11-10-waiting-connections.md).
- **Skipped candidates**: spawn conditions (needs your call on using complexity, per the adaptive-orchestration policy); ordered plan steps (waits on evidence of long coupled chains); semantic conflict detection and semantic locking ([ADR-0003](../docs/adr/0003-semantic-locking.md) is deferred and authorizes nothing); deadlock detection (no locks); world versions, entities, cognitive transactions, evidence and causal graphs, semantic memory, interaction routing, MVCC rebase, and consistency levels (proposed designs with no bounded first slice); Domain Lead and Reviewer/Planner/Tester agents (no slice-level design); OpenTelemetry (a new production dependency); microVM sandbox, signed grants, MCP nodes, A2A, distributed log store, log-driven context, input messages and mailboxes, and ADR-0014's later phases (distributed or unplanned); domain resource limits (no domain model) and complex priority scoring (no consumer).

## Last closed

I-004 (durable audit trail of security decisions) closed 2026-11-10 on its
exit criteria. S1 (T-085, the design) accepted with all four decisions; S2
(T-086, `SecurityDecision` events and `koteli-cli audit`) verified live
through a scratch daemon restart; feedback 2026-11-10: the user accepted S2.
Its deferred items (the tool-level decision points, longer retention than
the journal's, a per-task cap on repeated denials, tamper evidence, and
authenticated approver identity) stay in the
[Security Model](gaps.md#security-model-aspirational-docscoresecurity-modelmd)
audit-trail row.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The owning `docs/` page holds a throttling design with evidence, options, constraints, and unknowns, and you accept it. | T-087 | done |
| S2 | A scratch daemon flooded with local connections past the limit still answers an authenticated `koteli-cli status`, and `GET /metrics` counts the refusals. | T-088 | in_progress |

## Deferred

- The same bound on idle HTTP connections.
- A config key for the limits, a per-connection request rate, and a cap on authenticated connections, if a need shows up.

## Overrides in force

None
