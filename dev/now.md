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

- **ID**: I-002
- **Status**: approved (2026-11-10)
- **Outcome**: each delegated task gets a deterministic complexity score with its factors, visible in `task status`. When `agents.toml` declares `fast`, `balanced`, or `powerful` profiles, a task runs on the tier its score selects, so simple work stops paying for the strongest model.
- **Why now**: Design is still the highest class with an actionable item (skipped candidates below). [Complexity scoring](../docs/operations/model-router.md#complexity-scoring) and [model tiers](../docs/operations/model-router.md#model-tier-definitions) are designed as deterministic, no-AI rules. Their inputs exist: targets, code-graph coupling groups, dependents (I-001), and the assessed risk. Risk-profile routing already shows the profile-switching path. This work moves three Design rows (tiers, complexity scoring, complexity spawn conditions) and the Partial task-to-model mapping.
- **Source gaps**: [Model Router](gaps.md#model-router-aspirational-docsoperationsmodel-routermd) rows *Model tier definitions* and *Complexity scoring*; design in [model router](../docs/operations/model-router.md).
- **Scope**: a pure scoring function in `koteli_core` over what is known at delegation; the score and its factors recorded on the task and shown in `task status`; optional tier profiles selected by the design's thresholds (<0.3 Fast, <0.6 Balanced, else Powerful).
- **Non-goals**: confidence-driven escalation, spend-driven escalation, `Specialized` tiers, spawning decisions from the score, factors that need the finished change (lines changed, public-API break).
- **Key boundary** (approved 2026-11-10): a declared risk profile overrides the tier, because a high-risk task keeps its safety routing. Without tier profiles, routing is unchanged.
- **First Vertical Slice**: S1.
- **Dependencies**: none new. The score on the task is a persisted and wire change ([compatibility](../.agents/rules/compatibility.md)): an optional field, approved per hard rule.
- **Verification**: unit tests of the score per factor and threshold. Live: two delegations on a scratch daemon, one single-file and one multi-target coupled, show different scores in `task status` and, with tier profiles, different models in the task's usage ([live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md)).
- **Feedback checkpoint**: after S1, the user judges whether the score and its factors match their sense of the task before any routing uses them. Status: S1 delivered 2026-11-10; feedback 2026-11-10: the user approved the weights as they are.
- **Exit criteria**: S1 and S2 verified where they happen, and feedback recorded.
- **Skipped candidates**: semantic conflict detection and semantic locking ([ADR-0003](../docs/adr/0003-semantic-locking.md) is deferred and authorizes nothing, so it needs your decision); deadlock detection (no locks exist to deadlock); ordered plan steps (waits on timing data); world versions, entities, cognitive transactions, evidence and causal graphs, semantic memory, and interaction routing (proposed designs with open decisions and no bounded first slice); Domain Lead and Reviewer/Planner/Tester agents (no slice-level design); OpenTelemetry (a new production dependency); sandbox, signed grants, MCP nodes, A2A, and the distributed log store (distributed or infrastructure-sized, with no first slice).
- **Plan**: S1 in [task complexity score](../.agents/plans/2026-11-10-task-complexity-score.md); S2 in [tier routing](../.agents/plans/2026-11-10-tier-routing.md).

## Last closed

I-001 (impact analysis: a commit tells running tasks their reads went stale)
closed 2026-11-10 on its exit criteria. S1 (T-079) and S2 (T-080) verified
live; feedback 2026-11-10: the user marked it ok, with no changes requested.
Its deferred items (suspending and re-planning invalidated plans,
symbol-level impact) stay in the
[Impact Analysis Engine](gaps.md#semantic-analysis-partial-docsoperationssemantic-indexingmd)
gap row.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | Delegating a one-file task and a multi-target coupled task shows two different complexity scores in `task status`, each listing its factors; routing is unchanged. | T-081 | done |
| S2 | With `fast` and `powerful` profiles in `agents.toml`, those two tasks run on different models (task usage names each one); a task whose risk has a declared risk profile still runs on that profile. | T-082 | done |

## Deferred

- Escalating to a higher tier on low confidence or failure, and back down to a cheaper one.
- Complexity as a spawn condition ([agent model](../docs/agents/agent-model.md#spawn-conditions)).

## Overrides in force

None
