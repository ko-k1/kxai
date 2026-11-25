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

- **ID**: I-053
- **Status**: approved (by the user 2026-11-25, "approve")
- **Outcome**: the model router finishes what its rows list as missing: a **Specialized** tier (profiles declaring capabilities, such as vision or a language, that a task needing them is routed to); **routing a task across providers** by what it needs rather than only by risk, tier, and cost; **escalation driven by spend** (an attempt burning its budget without progress moves to a better model before it runs out); **re-routing within an attempt** (a model that cannot continue, such as a context overflow, hands the attempt to one that can, from its checkpoint); and complexity factors for **non-Rust** targets. Every choice stays the system's, from declared profiles, prices, and measured signals, never a model's (ADR-0013).
- **Why now**: the user chose routing and cost on 2026-11-25 after I-052 closed, ahead of semantic memory; every router row is Partial and builds on tiers, risk profiles, fallback, cost routing, checkpoints, and suspension already built.
- **Source gaps**: Model Router rows (all Partial): model tiers (Specialized), task-to-model mapping (re-routing within an attempt), complexity scoring (non-Rust), cost tracking + escalation (spend-driven), multi-provider routing (by task). Owning page: [model router](../docs/operations/model-router.md).
- **Scope**:
  - S1 (design, no code): what a capability is and how a task's needs are found deterministically (images in the brief, target languages, context size); the spend-escalation trigger (a share of the budget spent with no progress, from the measured attempt timing); which failures re-route mid-attempt and how the checkpoint carries over; the non-Rust structure factors; config (`capabilities`, thresholds) and any persisted plan fields, listed for the user.
  - S2 onward: one slice per capability S1 orders, each seen live with stub providers.
- **Non-goals**: learned or model-chosen routing; new providers; billing integrations.
- **Decisions to make**: the capability vocabulary; each trigger's thresholds; new config keys; whether `plan.routed` grows to record the new reasons.
- **First Vertical Slice**: S1's design.
- **Dependencies**: none (stub providers stand in for real ones).
- **Verification**: live checks with two or more stub providers (different models, prices, capabilities) on a scratch daemon; the gate on every slice.
- **Feedback checkpoint**: after S1, and after each slice.
- **Exit criteria**: each router row Done, or Partial with the user's agreement, each change seen live.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design on the model router page answers capabilities and task needs, spend escalation, re-routing within an attempt, non-Rust factors, and the config and persisted changes; the user decides; docs checks pass. | T-242 | done |
| S2 | R1: an attempt whose context window fills continues from its checkpoint on the next larger declared window, seen live. | to create | pending |
| S3 | C1: profile `capabilities` and task needs route to a profile that has them, seen live. | to create | pending |
| S4 | S1: spend-driven escalation, or a stop when the rest cannot pay, seen live. | to create | pending |
| S5 | N1: non-Rust import references in the complexity score, seen live. | to create | pending |

## Last closed

I-052 (specialist agent roles) closed 2026-11-25 on its exit criteria: the
design (S1, T-238) and three roles built and seen live on scratch daemons:
the Tester writes integration tests as an elevated or high-risk Rust task's
last step (S2, T-239); the Planner, the policy gateway on a `planner`
profile, orders steps the analysis could not (S3, T-240); Domain Leads
coordinate one area each of a plan with four or more steps across two or
more areas (S4, T-241). Rows Done: Domain Lead agent; Reviewer / Planner /
Tester agents. Still UNVERIFIED: a real model's Tester tests and Planner
order, an order between Domain Lead areas live, and the `tester` profile
live.

## Overrides in force

None.
