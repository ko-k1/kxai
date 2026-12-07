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
- When a step meets an approved decision with an existing mechanism, set the words of the decision beside what the mechanism does (each command confirmed, against a risk check that runs some commands unasked) and build what the words say or ask; never record the looser reading as settled. Reason: the commands of an auto turn were first built on the risk check of the `build` profile though the approved decision said each is confirmed, and only diff review caught it.
- Before a plan widens a default grant (write, shell, web), find each setting that refuses that grant when a turn or worker opens, such as `[agent_shell].mode = "disabled"` refusing a workspace granted `bash`, and state what the widened default does there. Reason: giving auto turns `bash` would have failed every auto turn on a daemon with its shell off, and no test configures that.
- Before a plan narrows what a tool, command, or validator accepts, find the tests that feed it inputs it will now refuse (scripted models and fixtures included) and list their migration in the plan's Tests table. Reason: a tightened guard fails every test built on the old input, and a migration the plan did not list is scope the user never saw.
- Before a plan changes a default the runtime falls back on (the model, an agent, a mode), list each entry point that starts a runtime or a turn on it (`koteli-cli chat` with its in-process runtime, `chat --resume`, `ask`, the TUI, the GUI) and give each a check in the Tests table, not only the one the acceptance names. Reason: removing the `mock` default was checked on `ask` alone and left `koteli-cli chat`, the default command, exiting 1 before its banner until the next slice drove it.
