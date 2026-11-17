---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-17
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-030
- **Status**: approved (the user, 2026-11-17: "approve, start S1")
- **Outcome**: a person using the TUI or the GUI sees each task's complexity score, its tier, and the factors behind it in the task detail, as `koteli-cli task status` already shows them, so they can see why tier routing picked the model it did.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the work comes from the Partial class. The user chose this one of three offline Partial deferrals on 2026-11-17. It was deferred at I-021 and again at I-024 and I-028 behind the real-model runs, which are now closed. Tier routing ([model router](../docs/operations/model-router.md#what-exists-today)) picks a task's model from this score, but only the CLI shows it, while the TUI and GUI task details already show the plan, risk, verification, checks, and timing next to where it belongs.
- **Source gaps**: [Complexity scoring](gaps.md#model-router) and [Model tier definitions](gaps.md#model-router) (Partial: "shown in `task status`"). Owning page: [model router](../docs/operations/model-router.md#what-exists-today). Data already on the wire: `TaskPlan.complexity` (`crates/protocol/src/task.rs:664`), drawn by `TaskComplexity::line()` for every client.
- **Scope**:
  - S1 (TUI): the task detail (`apps/tui/src/view/tasks/detail.rs`) gains a `Complexity:` line under `Plan:`, drawn by `TaskComplexity::line()`, with `-` when the task has no plan or no score; the model-router page and the gaps rows say the TUI shows it.
  - S2 (GUI): the task detail (`apps/gui/src/views.rs`) gains the same `Complexity:` row beside `Plan:`; docs and gaps rows follow.
- **Non-goals**: new score factors (lines changed, public-API break, coverage gap, architecture decision); the `Specialized` tier; showing which model or profile served an attempt; the task list columns; the web graph (it has no task detail); any protocol or wire change.
- **Decisions to make**: (the user) approve this Initiative.
- **First Vertical Slice**: S1: a scratch daemon's task, opened in the TUI task detail, shows `Complexity: 0.23 fast: files 1 (+0.03), …`.
- **Dependencies**: none; both slices are offline and use fields `get_task` already returns.
- **Verification**: per slice, a render test seen failing first (a task with a score shows the line; one without shows `-`), the focused `cargo test`, and the full gate. S1 also live: the real `koteli` against a scratch daemon on the `mock` provider, captured through a pseudo-terminal; if a mock task carries no score, that live sight is UNVERIFIED and said so. S2's live GUI sight is UNVERIFIED unless a display is available.
- **Feedback checkpoint**: after S1 (the TUI line as it looks).
- **Feedback**: none yet on S1.
- **Exit criteria**: both task details show the score, tested, with S1 seen live; docs and gaps rows updated; feedback recorded.
- **Deferred**: the other two offline candidates the user was offered: `koteli-cli chat` and `ask` resolving `allow_destructive` from the same three `koteli.toml` layers as the TUI (I-022), and more complexity factors (needs a design slice). Also I-029's deferrals below; its listed provider `400` was fixed since by T-146.
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) still waits on evidence: both recorded runs had at most 2 steps per plan ([adaptive orchestration](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2)). The rest are as I-017 recorded them and I-028 rechecked; no owning page changed since.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model; no consumer of priority).
  - Partial: CLI `allow_destructive` parity (the CLI is the stricter side, so no security override; offered, not chosen); more complexity factors (needs a design; offered, not chosen); the rest unchanged from I-028's list.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The TUI task detail shows `Complexity:` with score, tier, and factors (`-` without one); render test seen failing first; seen live through a pseudo-terminal on a scratch daemon; gate passes. | T-148 | done |
| S2 | The GUI task detail shows the same `Complexity:` row; test seen failing first; gate passes. | to create | pending |

## Last closed

I-029 (superseded read results stop eating the token budget) closed
2026-11-17 on its exit criteria: Option 2 built, with a long read chain
shown to bill less offline. S1 (T-143, #294) measured 13-read chains of
the Kilo run's outlined target through the real worker: re-sent tool
results were 62–82% of the billed tokens, and Option 2 saved 0% on
disjoint or sliding pages and 39–70% when windows were read again
([design](../docs/agents/worker-agent.md#read-chains-and-re-sent-tool-results-design)).
The user accepted Option 2 with Option 6. S2 (T-144, #295) built
`worker::superseded` through `ToolLoopObserver::shorten_tool_results`,
and the benchmark's line counts and read ranges; a 13-read scenario
merges at 134,565 worker input tokens, where without stubs it overflowed
the 32,000-token window after 8 reads. S3 (T-145) recorded the decision
and the unknowns. Feedback: the user said "continue" after S2, with no
change asked. Deferred: Option 5 (stubbing old reads by age) until a real
run's ranges show workers paging through new lines; a real-model re-check
(the user's call); the provider `400` ("thinking must be followed by
text") the Kilo run hit; I-028's deferrals (re-plan and staged-work
numbers, S6, staged-work retention, I-024's deferrals).

## Overrides in force

None
