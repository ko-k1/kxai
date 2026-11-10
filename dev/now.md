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

- **ID**: I-003
- **Status**: approved (2026-11-10)
- **Outcome**: a design, accepted by the user, for a durable event journal behind the existing `EventJournal` port: what is kept, where, for how long, how it is read back after a restart, and what it must never hold. Then a first slice that keeps one day's events across a daemon restart, so `koteli-cli trace` and `task status` history survive it.
- **Why now**: no Design-class gap is actionable (skipped candidates below), so the next class is Not Yet Documented. Among its four rows, the durable journal unblocks the most: the security audit trail, the causal graph, and replaying a task's history after a restart all need events that outlive the process, and [ADR-0001](../docs/adr/0001-event-driven-runtime.md) already allows one behind `EventJournal` without picking a technology. The other three are narrower: rate limiting is one boundary, and domain resource limits and priority scoring have no consumer yet.
- **Source gaps**: [Durable or distributed event journal](gaps.md#event-system-aspirational-docscoreevent-systemmd); owning page [event system](../docs/core/event-system.md#future-work).
- **Scope**: S1 researches and writes the design in `docs/core/event-system.md` (evidence, options, constraints, unknowns) with no production code. S2 builds a single-process file journal from that design, if you accept it.
- **Non-goals**: distributed or networked journals (NATS and the like), event sourcing that rebuilds runtime state from events, the audit trail's tamper evidence, and changing which events are published.
- **Key decisions the design will put to you**: storage (append-only files under `~/.koteli/runtime/<project-hash>/` vs an embedded database, which would be a new dependency); retention (by age, size, or both); what is redacted before writing (model reasoning and tool output may hold secrets or personal data); and the on-disk format, which is a persisted schema.
- **First Vertical Slice**: S1.
- **Dependencies**: S1 none. S2 may need a production dependency or a persisted schema, both ask-first.
- **Verification**: S1, the design page with links that pass the checks and your acceptance. S2, a scratch daemon restarted mid-session whose `trace` still shows the earlier task's events.
- **Feedback checkpoint**: after S1, you accept, change, or drop the design before any code. Status: 2026-11-10 the user set the direction (storage replaces memory; full content, hardened) and accepted the revised design.
- **Exit criteria**: the design accepted, S2 verified where it happens, and feedback recorded.
- **Skipped candidates**: spawn conditions (the design leaves it to the adaptive-orchestration policy with no rule for using complexity, so it needs your call); ordered plan steps (waits on evidence of long coupled chains, and plans are not kept in task records to read it from); semantic conflict detection and semantic locking ([ADR-0003](../docs/adr/0003-semantic-locking.md) is deferred and authorizes nothing); deadlock detection (no locks); the audit trail (no design beyond the gap, and it needs this journal first); world versions, entities, cognitive transactions, evidence and causal graphs, semantic memory, and interaction routing (proposed designs with no bounded first slice); Domain Lead and Reviewer/Planner/Tester agents (no slice-level design); OpenTelemetry (a new production dependency); sandbox, signed grants, MCP nodes, A2A, distributed log store, log-driven context, and ADR-0014's later phases (distributed or unplanned).
- **Plan**: S1 is the design itself, in [event system](../docs/core/event-system.md#durable-journal-design); S2 in [file event journal](../.agents/plans/2026-11-10-file-event-journal.md).

## Last closed

I-002 (complexity-scored model tiers) closed 2026-11-10 on its exit
criteria. S1 (T-081, the complexity score) and S2 (T-082, tier routing)
verified live; feedback 2026-11-10: the user approved the weights after S1
and approved S2. Its deferred items (escalating a tier on low confidence or
failure and back down, complexity as a spawn condition, a `Specialized`
tier) stay in the
[Model Router](gaps.md#model-router-aspirational-docsoperationsmodel-routermd)
gap rows.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | `docs/core/event-system.md` holds a durable-journal design with evidence, options, constraints, and unknowns, and you accept it. | T-083 | done |
| S2 | A scratch daemon restarted mid-session still shows the earlier task's events in `koteli-cli trace`, with known secret shapes masked in the file. | T-084 | in_progress |

## Deferred

- The audit trail's tamper evidence and authenticated approver identity.
- Replaying runtime state from the journal.

## Overrides in force

None
