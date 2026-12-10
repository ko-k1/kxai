---
name: select-work
description: Selects the next koteli development work by the Development Priority (Design, then Not Yet Documented, then Partial, then Done) and resumes the active Initiative in dev/now.md first. Use at the start of a session the user gave no concrete task, after finishing a task when the next one must be chosen, or when the user asks what to build next or to prioritize gaps. Not for a task the user already scoped, unless they ask to reprioritize it.
---

# Select work

Produces the next piece of work with the user's approval behind it: the next Slice of the active Initiative, or one new Initiative in `dev/now.md` whose queue rows each carry an observable acceptance. The policy behind each step, and the definitions of actionable, override, and Slice, are in the [agent development flow](../../../docs/quality/agent-development-flow.md).

1. Explicit request wins: if the user named a task or outcome, do that and stop here.
2. Resume: read [`dev/now.md`](../../../dev/now.md). If an Initiative is `approved`, take the first Slice in its queue that is not `done` and work it through [plan-change](../plan-change/SKILL.md) under the Initiative's approval. If it is `proposed`, ask the user to approve, change, or drop it. If the next Slice is blocked, name the blocker (design, dependency, user decision, or environment) and resolve or report it; never switch to an easier unrelated task.
3. Rank (only when `now.md` says `None`): read [`dev/gaps.md`](../../../dev/gaps.md), then the owning design page and the code for each candidate in the highest class first. Take the highest class with an actionable candidate: its design decides enough for a First Vertical Slice with observable acceptance, its dependencies can be built now, and no user decision is open. Note each skipped candidate and why.
4. Break ties inside the class only: enables several capabilities, then direct user value, then a clear First Vertical Slice, then risk reduction, then feasible dependencies. Ease, near-completion, and a low file count never count.
5. Define one Initiative in `dev/now.md` with status `proposed`: outcome, why now, source gaps and designs, scope, non-goals, First Vertical Slice, a short queue ending with a review Slice (step 9), dependencies, verification evidence, feedback checkpoint, exit criteria, deferred items. Each queue row has an observable acceptance, a task, and a state: the task is a `T-NNN` under `Active` in [`dev/tasks.md`](../../../dev/tasks.md), or `to create` while the Slice is still `pending`; create the task when its Slice starts. Spanning sessions: save the full plan in `.agents/plans/` and link it. Present it and wait for approval.
6. Not Yet Documented: the first Slices research and write the design (evidence, options, constraints, unknowns) in its owning `docs/` page. No production code until a bounded slice and its acceptance are clear.
7. After each verified Slice: mark it `done` in the queue, move its task to `Completed`, update the row in `dev/gaps.md`. The next Slice is the next task (one task per session) and needs no fresh Initiative approval.
8. Expose the First Vertical Slice for feedback: say how to exercise it, what is verified, and what is UNVERIFIED. Record feedback, or its absence, at the checkpoint; silence is not approval for more scope.
9. Close on the exit criteria, not on every gap reaching Done, and only once the review Slice is done: [review-change](../review-change/SKILL.md) over the Initiative's whole implementation (the diff from before its first Slice to its last merge), each verified finding fixed with a test seen failing first or deferred by the user, recorded in its task. Then set `now.md` back to `None`, remove its queue, and leave optional refinements in their class. Reason: I-092's review found two interrupt races its slices' own checks had passed.

## Gotchas

- An override is only security or integrity, a defect blocking the Initiative, a needed dependency, or the user. Record it in `now.md` or the task. "Easy", "almost done", and "the Partial list is long" are not overrides.
- A Design row can wait on evidence (for example "only if the data shows …"): that is not actionable yet; skip it with the reason.
- The hard rules' [ask-first list](../../../AGENTS.md#hard-rules) still applies inside an approved Initiative, and so does a material scope change.
- `python scripts/check_agent_files.py` checks `now.md` against `tasks.md`; run it after editing either.
- Run `git fetch` and read `dev/now.md` as `origin/dev` has it before step 2: a local `dev` behind origin shows an Initiative as closed or None while a newer one is proposed or approved, and ranking from it duplicates work.
- Before an Initiative names the user-facing path its fix serves, find that call's production callers in the current code (not delegating wrappers or tests): a design's Evidence describes the code before its build slices and later Initiatives, so a path it cites may have moved, and the Initiative then guards code nothing calls.
- A design slice reads the rules of the paths its recommendation will touch (the routing table in AGENTS.md) before recommending: a design that breaks a rule is found only when its build slice starts.
