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

- **ID**: I-004
- **Status**: approved (2026-11-10)
- **Outcome**: a design, accepted by the user, for a durable audit trail of security decisions: which allowed and denied decisions are recorded, what each record holds and must never hold, where it lives and for how long, and how an operator reads it. Then a first slice where a denied repository access and a declined destructive-tool confirmation in a scratch daemon both show up in the trail after a restart.
- **Why now**: the audit trail is a Design-class row, the highest class, and its blocker is gone: I-003 skipped it because it needed events that outlive the process, and the durable journal now provides them. The other Design rows are still skipped for the reasons below. The journal's own page says it is not an audit log, and today denials reach only `tracing` logs, with no event type, scattered across `agents` and `application`, so nothing durable answers "what was refused, and what was allowed, for this task".
- **Source gaps**: [Audit trail (security events)](gaps.md#security-model-aspirational-docscoresecurity-modelmd); owning page [security model](../docs/core/security-model.md#audit-and-known-gaps), which names the trail in one sentence and so has no design yet.
- **Scope**: S1 researches and writes the design in `docs/core/security-model.md` (evidence, options, constraints, unknowns) with no production code. S2 records the first decisions from that design, if you accept it.
- **Non-goals**: tamper evidence (hash chains, signatures), authenticated approver identity, signed capability grants, shipping the trail off the machine, and changing what is allowed or denied.
- **Key decisions the design will put to you**: which decision points are recorded (candidates: `CapabilityEnforcer` read/write/proposal checks, `RuntimeError::ChildOutsideAuthority`, `CommandPolicy` and `[[command_tool]]` value refusals, destructive-tool confirmations, commit binding); denials only, or allowed decisions too, given that allowed reads are frequent; audit events in the existing journal or a separate file with its own retention (the journal keeps 7 days by default); and the record shape, which is a persisted and wire schema.
- **First Vertical Slice**: S1.
- **Dependencies**: S1 none. S2 builds on the durable journal; new event kinds or a separate file are a persisted schema, ask-first.
- **Verification**: S1, the design page with links that pass the checks and your acceptance. S2, a scratch daemon where a task is denied a write outside its grant and a destructive tool call is declined, then restarted, and the trail still shows both decisions with the task, agent, resource, and reason.
- **Feedback checkpoint**: after S1, you accept, change, or drop the design before any code. Status: 2026-11-10 the user accepted all four decisions as written.
- **Exit criteria**: the design accepted, S2 verified where it happens, and feedback recorded.
- **Plan**: S1 is the design itself, in [security model](../docs/core/security-model.md#audit-trail-design); S2 in [audit trail decisions](../.agents/plans/2026-11-10-audit-trail-decisions.md).
- **Skipped candidates**: spawn conditions (needs your call on using complexity, per the adaptive-orchestration policy); ordered plan steps (waits on evidence of long coupled chains); semantic conflict detection and semantic locking ([ADR-0003](../docs/adr/0003-semantic-locking.md) is deferred and authorizes nothing); deadlock detection (no locks); world versions, entities, cognitive transactions, evidence and causal graphs, semantic memory, interaction routing, MVCC rebase, and consistency levels (proposed designs with no bounded first slice); Domain Lead and Reviewer/Planner/Tester agents (no slice-level design); OpenTelemetry (a new production dependency); microVM sandbox, signed grants, MCP nodes, A2A, distributed log store, log-driven context, and ADR-0014's later phases (distributed or unplanned). The Not Yet Documented rows (rate limiting, domain resource limits, priority scoring) rank below any actionable Design row.

## Last closed

I-003 (durable event journal) closed 2026-11-10 on its exit criteria. S1
(T-083, the design) accepted; S2 (T-084, a file journal behind
`EventJournal`) verified live through a scratch daemon restart; feedback
2026-11-10: the user accepted the revised design after S1 and accepted S2.
Its remaining items (a failed-append counter on `GET /metrics`, task lookups
without a scan, distributed journals) stay in the
[Event System](gaps.md#event-system-aspirational-docscoreevent-systemmd) gap
row; the audit trail's tamper evidence and approver identity stay in the
[Security Model](gaps.md#security-model-aspirational-docscoresecurity-modelmd)
audit-trail row; replaying runtime state stays out of scope.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | `docs/core/security-model.md` holds an audit-trail design with evidence, options, constraints, and unknowns, and you accept it. | T-085 | done |
| S2 | In a scratch daemon, a denied out-of-grant write and a declined destructive-tool call both appear in the audit trail with task, agent, resource, and reason, and still do after a restart. | T-086 | in_progress |

## Deferred

- Tamper evidence for the trail and authenticated approver identity.
- The tool-level decision points (`command_value`, `shell_policy`, `project_path`), which need the bus in tool runtimes.
- A per-task cap on repeated denials, if a denial loop shows up.

## Overrides in force

None
