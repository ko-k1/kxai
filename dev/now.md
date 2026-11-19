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

- **ID**: I-040
- **Status**: approved (by the user 2026-11-19: "approve I-040")
- **Outcome**: a delegated task runs on the cheapest declared model that can still do it, instead of a fixed profile: when a task's `budget-usd` cannot afford its routed model, it is routed down to a declared cheaper one rather than refused, and the choice and its reason show in `task status`.
- **Why now**: every in-scope row of the [release scope](gaps.md#release-scope) has its remaining parts deferred by the user, so the next work is the first **Stretch** item, "routing by cost or tier". Routing by tier is built (`fast`/`balanced`/`powerful` profiles, [model router](../docs/operations/model-router.md#what-exists-today)); routing by cost is not ([Task-to-model mapping](gaps.md#model-router): "Missing: routing by cost"). The pace allows it: `git rev-list --count origin/dev` is 1,541, against about 2,300 for the end of the implementation phase ([release milestones](../docs/operations/release.md#release-milestones)). Today the pieces exist separately: `resolve_task_backend` picks one profile by risk, then tier, then `escalate` (`crates/application/src/agent/factory.rs:473`), and `charge_spend_budget` refuses an attempt once a budget is spent and otherwise only lowers its token cap (`factory.rs:516`), so a budgeted task fails `failed (budget)` even when a declared cheaper model could finish it. The design page says only "cheap models first" and "Balanced → best quality-per-cost" ([design principle](../docs/operations/model-router.md#design-principle)), which does not decide a build, so S1 designs it.
- **Source gaps**: [Task-to-model mapping](gaps.md#model-router) (routing by cost), [Multi-provider routing](gaps.md#model-router) (routing by cost), [Cost tracking + escalation](gaps.md#model-router) (back down to a cheaper model, only as far as S1's design needs it). Owning page: [model router](../docs/operations/model-router.md).
- **Scope**:
  - S1 (design): in the model-router page, the evidence with code citations (routing order, `escalate`, `budget-usd`, `[prices]`, usage records), what the local usage logs show (3 records here, so likely too thin), options (for example down-routing when the rest of a budget cannot buy the routed model's expected tokens; choosing among declared tier profiles by `[prices]`; a per-profile `cost-class` with no prices), constraints (no vendor prices shipped, unpriced models, the "never quietly run on the model it was routed away from" rule for risk profiles), unknowns, and a recommended S2 with observable acceptance.
  - S2 (code): build the accepted recommendation, with `task status`, `get_task`, and the daemon log saying which model was chosen for cost and why.
  - S3 (live): one delegated task through the [live delegation check](../.agents/skills/live-check-delegation/SKILL.md) with two priced stub profiles, showing the cost route taken, recorded in the page.
- **Non-goals**: `Specialized`, re-routing within an attempt, escalation driven by spend (deferred); shipping vendor prices; changing how risk profiles win.
- **Decisions to make**: S1's recommendation, by the user; a new `agents.toml` key is a config change (ask first, [compatibility](../.agents/rules/compatibility.md)); a new field in `get_task` is a wire addition.
- **First Vertical Slice**: S1: the design section names the rule that picks a cheaper model, the case today's code refuses that it would run, and the acceptance S2 must show.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: code citations, check_docs and the link check; S2: a test seen failing first, a budgeted task refused before and routed down after (commands and output), focused tests, the full gate; S3: the live run's commands and output verbatim.
- **Feedback checkpoint**: after S1 (the design needs acceptance), and after S3. S1: the user accepted the design (candidates A, trigger 1) and approved `plan.routed` as an optional persisted and wire field (R1), 2026-11-19.
- **Exit criteria**: S1 to S3 done; a budgeted task that today fails `failed (budget)` with a cheaper model declared runs on it instead, seen live; feedback recorded.
- **Deferred**: the rest of the Model Router rows' deferred parts; the other Stretch items (asking a human mid-task, OpenTelemetry, transitive impact), ranked next.
- **Skipped candidates**:
  - Design and Not Yet Documented: every row is deferred past the official release by the user ([release scope](gaps.md#release-scope)).
  - Partial: every in-scope Partial row's remaining parts are deferred there too; what each row already does is Done for the pre-release.
  - Stretch: routing by tier is already built, so the first item reduces to routing by cost.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The [model router](../docs/operations/model-router.md) page has a design section with code citations, the usage evidence, options, constraints, unknowns, and a recommended S2 with observable acceptance; the user accepts it; `check_docs.py` and the link check pass. | T-178 | done |
| S2 | The accepted recommendation is built: a test seen failing first; a budgeted task that was refused is routed to the cheaper declared model, shown in `task status` and the daemon log; docs, the Model Router rows, and `CHANGELOG.md` updated; gate passes. | to create | pending |
| S3 | A live delegated task through the stub-model check takes the cost route, commands and output recorded in the model-router page. | to create | pending |

## Last closed

I-039 (journal task lookups without a scan) closed 2026-11-19 on its exit
criteria. The user approved it ("approve I-039"). S1 (T-175, #346)
designed the lookup and measured 1.24 s per missed lookup on a 250 MiB
journal. S2 (T-176, #347) made `FileEventJournal` remember each task's and
agent's creation cursor and read only the segments from it, off the async
workers: a task created three segments before the newest dropped from
1.242 s to 148 ms; a task whose span is every segment, or one from before a
restart, still reads every segment. S3 (T-177, #348) recorded the user's
deferrals past the official release: Ordered plan steps (S6), a parent's
staged sub-task work across its retry, audit retention and the per-task
denial cap, and Podman. Feedback: none ("close I-039, no feedback").
Deferred: distributed or shared journals, a failed periodic sync left
uncounted (a stated limit), and a live delegation whose root task's
creation left the cache (UNVERIFIED).

## Overrides in force

None
