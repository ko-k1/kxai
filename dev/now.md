---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-05
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-001
- **Status**: approved (2026-11-05)
- **Outcome**: when a task commits, every running task that read a file the commit changed learns it at once, re-reads before it finishes, and `task status` and the event stream say so — instead of finding out only when its own commit fails `reads_unchanged`.
- **Why now**: Design is the highest class with an actionable item. Ordered plan steps (S6) waits on timing data, so it is not actionable. [Impact analysis](../docs/semantic/world-state.md#impact-analysis) is designed, its precursors exist (each attempt's recorded reads, the code graph's dependents, worker steering), and it is the first step toward three other Design rows: semantic conflict detection, semantic locking, and dependency-aware invalidation.
- **Source gaps**: [Impact Analysis Engine](gaps.md#semantic-analysis-partial-docsoperationssemantic-indexingmd); design in [world state](../docs/semantic/world-state.md#impact-analysis) and [consistency model](../docs/core/consistency-model.md#future-design).
- **Scope**: file-level impact of a committed change on running tasks in one daemon: classify each as unaffected or stale, tell stale workers, record and show it; then dependents through the code graph.
- **Non-goals**: world versions, entities, symbol-level impact, suspending or re-planning invalidated plans, rebase, cross-daemon state.
- **First Vertical Slice**: S1.
- **Dependencies**: none new. A new event is a wire change ([compatibility](../.agents/rules/compatibility.md)); the typed client already skips unknown events.
- **Verification**: a runtime test with two overlapping tasks, and one live run through a scratch daemon ([live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md)).
- **Feedback checkpoint**: after S1, the user runs two delegations that touch shared files and judges whether the notice helps. Status: S1 and S2 delivered 2026-11-05; feedback not yet given.
- **Exit criteria**: S1 and S2 verified where they happen, and feedback recorded.
- **Plan**: S1 in [impact stale reads](../.agents/plans/2026-11-05-impact-stale-reads.md); S2 in [impact dependents](../.agents/plans/2026-11-05-impact-dependents.md).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | Task A commits `x.rs` while task B, which read `x.rs`, runs: B's worker gets a notice naming `x.rs` before its next turn, and `task status` for B shows it went stale and why. | T-079 | done |
| S2 | Same, when B read only a file that depends on `x.rs` (code-graph `module_graph` dependents): B is told it may be affected, with the edge as provenance. | T-080 | done |

## Deferred

- Suspending a task whose plan a commit invalidates, and re-planning it (the design's `invalid` and `affected plan` branches).
- Symbol-level impact, which needs resolved edges.

## Overrides in force

None
