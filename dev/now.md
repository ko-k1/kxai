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

- **ID**: I-052
- **Status**: approved (by the user 2026-11-25, "approve")
- **Outcome**: delegated work gets specialist agents beyond today's worker, coordinator, and independent reviewer: a **Tester** that writes or extends tests for a change's behavior before review, a **Planner** that decomposes a task the rules cannot split confidently, and a **Domain Lead** that owns a crate or area's share of a large task; each with its own compiled authority, context, and profile, routed by the system's policy (ADR-0013), never by a model's choice.
- **Why now**: the user chose agent roles on 2026-11-25 ("More agent roles") after I-051 closed, ahead of routing and semantic memory; they build directly on the coordinator, review, and ordered steps, and change task outcomes soonest.
- **Source gaps**: [Domain Lead agent](gaps.md), [Reviewer / Planner / Tester agents](gaps.md) (Design); Root Coordinator agent, Full Orchestrated specialists (AO7) (Partial). Owning pages: [agent model](../docs/agents/agent-model.md), [adaptive orchestration](../docs/core/adaptive-orchestration.md).
- **Scope**:
  - S1 (design, no code): which roles, in what order, and how each fits the policy, authority (grants), plans, verification, and budgets: when the Tester runs (high and elevated risk, after the implementer, before review?), what it may write (test files only), how its tests count as evidence; when the Planner replaces the LLM gateway's grouping; what a Domain Lead owns and how it nests under the coordinator. Wire, persisted, and config changes listed for the user.
  - S2: the first role S1 picks (expected: Tester), seen live.
  - S3, S4: the next roles, each seen live.
- **Non-goals**: user-defined roles; agent-to-agent negotiation beyond review disputes; semantic memory.
- **Decisions to make**: the roles and their order; each role's trigger and grants; new `agents.toml` profiles (`tester`, `planner`, `domain-lead`); how specialist outcomes enter verification.
- **First Vertical Slice**: S1's design.
- **Dependencies**: none.
- **Verification**: live checks with the scratch daemon and stub model per role, and a Cargo crate so the Tester's tests run; the gate on every slice.
- **Feedback checkpoint**: after S1, and after each role.
- **Exit criteria**: the chosen roles built and seen live; their gap rows Done or Partial with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design (in the adaptive orchestration page) answers each role's trigger, grants, context, profile, place in plans and verification, and the wire/persisted/config changes; the user decides; docs checks pass. | T-238 | done |
| S2 | The Tester (T1) runs live on a scratch daemon and its outcome shows in `task status` and the delegation report. | to create | pending |
| S3 | The Planner (P1): the gateway on a `planner` profile orders groups, seen live. | to create | pending |
| S4 | The Domain Lead (D1): a nested coordinator per crate, seen live. | to create | pending |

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
