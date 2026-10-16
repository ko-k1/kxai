---
name: plan-change
description: Plans a koteli change and gets agreement before any code is written. Use when a task touches more than two files, changes behavior, a public API, a wire or persisted format, or dependencies, or when the user asks for a plan. Drafts the plan from assets/plan.md.
---

# Plan a change

1. Explore: read the target crate, its `docs/` page, and the rules for its paths ([routing table](../../../AGENTS.md#where-to-look-next)), and recall earlier work with `git log --oneline -i --grep="<term>"`. Check each doc claim you rely on against the page's `Status` line.
2. Draft the plan with the sections of [assets/plan.md](assets/plan.md): goal, scope and non-goals, file changes, behavior and compatibility, tests, verification, risks, approvals needed.
3. Validate it before showing it: every file exists and is in scope, every approval item from the [hard rules](../../../AGENTS.md#hard-rules) is listed, and the approach is feasible. If not, discard it and redraft. Reason: invalid plans cause out-of-scope edits and wasted retries.
4. Present it and wait for agreement. Write no code before that.
5. Work that spans sessions or needs a record: save it as `.agents/plans/YYYY-MM-DD-<slug>.md` and keep its progress log current — it is the handoff to the next session. When done, set its status to complete and leave it as history.
