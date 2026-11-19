---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-19
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-041
- **Status**: approved ("approve I-041", 2026-11-19)
- **Outcome**: a delegated worker that cannot go on without a human's decision (an ambiguous description, two readings of a criterion, a choice outside its targets) asks the human whose chat delegated it, waits off the task deadline for a bounded time, and continues with the answer; with no answer, or no human to ask, it goes on as today. The question, the answer, and the wait show in `task status` and the daemon log.
- **Why now**: every in-scope row of the [release scope](gaps.md#release-scope) has its remaining parts deferred, and I-040 built the first **Stretch** item (routing by cost; routing by tier was already built). The second is "asking a human mid-task" ([Evidence-based completion (AO6)](gaps.md#adaptive-orchestration): "Missing: ... asking a human mid-task"). The pace allows it: `git rev-list --count origin/dev` is 1,556, against about 2,300 for the end of the implementation phase ([release milestones](../docs/operations/release.md#release-milestones)). No design decides it: the re-evaluation design lists it only as "No channel exists to ask mid-task; the completion gate asks only at the merge. Deferred." ([actions considered](../docs/core/adaptive-orchestration.md#actions-considered)), so S1 designs it. The parts exist separately: the completion gate asks the delegating chat's human through the turn's confirmation channel, which already carries a free-text answer (`ConfirmationAction::AskAgent`), but only yes or no at the merge (`crates/application/src/daemon/chat/coding_task/approval.rs`); a worker already waits for a human when steered, off the task deadline through its wait clock and bounded at 30 minutes (`HUMAN_WAIT_LIMIT`, `crates/agents/src/worker/steering.rs`), but only when the human starts it.
- **Source gaps**: [Evidence-based completion (AO6)](gaps.md#adaptive-orchestration) (asking a human mid-task). Owning page: [adaptive orchestration](../docs/core/adaptive-orchestration.md).
- **Scope**:
  - S1 (design): a section in the adaptive-orchestration page with the evidence and code citations (the completion gate's channel, `AskAgent`, steering's wait clock and limit, the per-attempt timing's human wait, what a split task's sub-agents and a `koteli-cli ask` turn have to answer with), options (for example a worker tool `ask_human` over the turn's confirmation channel; a new wire message; asking only through the steering pane), what decides when a worker may ask (rate and count limits, risk, so a model cannot stall a task on questions), what happens with no answer or no human, constraints, unknowns, and a recommended S2 with observable acceptance.
  - S2 (code): build the accepted recommendation, offline with the scripted stub, with the question, answer, and wait in `task status`, `get_task`, and the daemon log.
  - S3 (live): one delegated task through the [live delegation check](../.agents/skills/live-check-delegation/SKILL.md) whose stub model asks, answered from the chat, recorded in the page.
- **Non-goals**: escalation of the mode and more re-plans (deferred); the runtime suspending agents itself ([Suspension mechanism](gaps.md#agent-hierarchy), deferred); asking anyone other than the delegating human; changing the completion gate.
- **Decisions to make**: S1's recommendation, by the user; a new tool is a worker capability, and a new wire message, persisted field, or event is a compatibility change (ask first, [compatibility](../.agents/rules/compatibility.md)).
- **First Vertical Slice**: S1: the design section names how a worker asks, who answers and through which client, the limits on asking, and the acceptance S2 must show.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: code citations, check_docs and the link check; S2: a test seen failing first, a delegated task whose worker asks and continues with the answer, and one that times out and goes on (commands and output), focused tests, the full gate; S3: the live run's commands and output verbatim.
- **Feedback checkpoint**: after S1 (the design needs acceptance), and after S3. S1: the user accepted the recommendation ("confirmed recommendation"): option A, 2 questions per task, 300 s each, every risk level, and the optional per-attempt `questions` field as a persisted and wire addition, 2026-11-19.
- **Exit criteria**: S1 to S3 done; a delegated worker asks the delegating human mid-task and uses the answer, seen live; feedback recorded.
- **Deferred**: the rest of AO6's deferred parts; the other Stretch items (OpenTelemetry, transitive impact), ranked next.
- **Skipped candidates**:
  - Design and Not Yet Documented: every row is deferred past the official release by the user ([release scope](gaps.md#release-scope)).
  - Partial: every in-scope Partial row's remaining parts are deferred there too.
  - Stretch: routing by cost or tier is built (I-040 and earlier), so asking a human mid-task is next in the recorded order.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The [adaptive orchestration](../docs/core/adaptive-orchestration.md) page has a design section with code citations, options, limits on asking, constraints, unknowns, and a recommended S2 with observable acceptance; the user accepts it; `check_docs.py` and the link check pass. | T-181 | done |
| S2 | The accepted recommendation is built: a test seen failing first; a delegated task whose worker asks gets the answer and continues, and one with no answer goes on after the limit, shown in `task status` and the daemon log; docs, the AO6 row, and `CHANGELOG.md` updated; gate passes. | to create | pending |
| S3 | A live delegated task through the stub-model check asks the delegating human and uses the answer, commands and output recorded in the adaptive-orchestration page. | to create | pending |

## Last closed

I-040 (route a budgeted task down to a cheaper model) closed 2026-11-19 on
its exit criteria. The user approved it ("approve I-040"). S1 (T-178, #351)
designed routing by cost; the user accepted candidates A (declared tier and
own profiles, priced and cheaper), trigger 1 (the budget's cap on the
routed model is below the attempt's token limit), and `plan.routed` as an
optional persisted and wire field. S2 (T-179, #352) built it in
`charge_spend_budget`, shown in `task status`, `get_task`, the TUI and GUI
details, and the daemon log. S3 (T-180, #353) saw it live: with
`budget-usd = 0.25` on a $10-per-million `build` profile and a
$0.40-per-million `balanced` one, the task ran on `balanced` with 625,000
tokens instead of 25,000; without `balanced` it stayed on `build`.
Feedback: none ("close, no feedback"). Deferred: whether a cheaper model
with a full limit finishes more often than a capped dearer one, and how
often the dearest-price cap routes down an attempt that would have fit
(both UNVERIFIED, no real-model run had a budget bind); cost routing of
gateway and review calls; `Specialized`, re-routing within an attempt, and
spend-driven escalation.

## Overrides in force

None
