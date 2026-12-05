---
name: plan-change
description: Plans a koteli change and gets agreement before any code is written. Use when a task touches more than two files, changes behavior, a public API, a wire or persisted format, or dependencies, or when the user asks for a plan. Drafts the plan from assets/plan.md.
---

# Plan a change

Produces a plan the user has agreed to: it names every file, every behavior change, and the check that will prove each one. Planning ends there. It does not choose the work ([select-work](../select-work/SKILL.md)), and no code is written until the plan is agreed.

1. Explore: read the target crate, its `docs/` page, and the rules for its paths ([routing table](../../../AGENTS.md#where-to-look-next)), and recall earlier work with `git log --oneline -i --grep="<term>"`. Check each doc claim you rely on against the page's `Status` line.
2. Draft the plan with the sections of [assets/plan.md](assets/plan.md): goal, scope and non-goals, file changes, behavior and compatibility, tests, verification, risks, approvals needed.
3. Validate it before showing it: every file exists and is in scope, every approval item from the [hard rules](../../../AGENTS.md#hard-rules) is listed, and the approach is feasible. If not, discard it and redraft. Reason: invalid plans cause out-of-scope edits and wasted retries.
4. Present it and wait for agreement. Write no code before that. Exception: a Slice of the `approved` Initiative in [`dev/now.md`](../../../dev/now.md) is already agreed while it stays inside that Initiative's scope and non-goals ([approval](../../../docs/quality/agent-development-flow.md#approval)); state its plan and proceed. Still ask before anything on the hard rules' ask-first list or a material scope change. When evidence invalidates the plan, stop that slice, update the plan, and ask only about the changed decision.
5. Work that spans sessions or needs a record: save it as `.agents/plans/YYYY-MM-DD-<slug>.md` and keep its progress log current — it is the handoff to the next session. When done, set its status to complete and leave it as history.

## Gotchas

- Before a plan claims an input is accepted (a target, path, or argument), follow it through every validator on its production path to where it is used, not only the first parser. Reason: a plan rested on `run_coding_task` normalizing `.` as the whole root while the daemon's `validate_target` refused it, which a linked test found only mid-slice.
