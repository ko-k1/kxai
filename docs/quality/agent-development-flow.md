---
title: Agent Development Flow
tags: [agents, development-flow, prioritization, workflow]
related:
  - ../../AGENTS.md
  - ../../.agents/README.md
  - ../../.agents/skills/select-work/SKILL.md
  - ../../.agents/skills/plan-change/SKILL.md
  - ../../dev/INDEX.md
  - ../../dev/now.md
  - ../../dev/gaps.md
  - ../../dev/tasks.md
  - ../document-manifest.md
glossary: [Initiative, Slice, First Vertical Slice, Development Priority]
priority: required
reading_order: 2
---

# Agent Development Flow

Status: **Current — repository policy** as of 2026-12-11.

## Goal

Development advances toward new user-visible capabilities instead of
repeatedly spending time on the easiest remaining parts of existing
implementations. For unassigned work the default selection order is:

**Design > Not Yet Documented > Partial > Done**

The order is a selection policy, not a demand that every item of a higher
class be finished before lower-class work is allowed. The flow selects one
meaningful capability, builds a useful slice of it, gathers real usage
feedback, and revisits the design when evidence justifies it.

This page changes the development process, not the runtime architecture.

## Goals and non-goals

Goals:

- Apply the priority order consistently; turn Design gaps into useful
  vertical slices and undocumented accepted needs into research and design.
- Keep unrelated Partial cleanup from displacing the active capability.
- Separate implementation completion from ongoing research.
- Keep the existing security, integrity, verification, and user-approval
  boundaries, with a lightweight process.

Non-goals:

- Completing every gap, or bringing every Partial item to Done.
- Treating Done as permanent or research as finished.
- A project-management service, database, scheduler, or external dependency.
- Replacing `improve-agents`, allowing autonomous instruction edits, or fixed
  feature/maintenance quotas.

## Priority classes

| Rank | Class | Meaning | Default action |
|---:|---|---|---|
| P1 | **Design** | An accepted mechanism is designed in an owning document, but the behavior is not implemented. | Build the first useful vertical slice from the existing design. Do not wait for the whole design to be exhaustively specified. |
| P2 | **Not Yet Documented** | A concrete, accepted gap is known, but no authoritative design exists — at most a one-line mention or a "current limits" bullet. | Research the problem, inspect existing mechanisms, record evidence and options, then write or update the design. No production implementation first. |
| P3 | **Partial** | Some real behavior exists, but the documented scope is incomplete. | Defer by default. Continue only when the active Initiative's scope includes it or an [override](#overrides) applies. |
| P4 | **Done** | The current implementation scope is satisfied and evidenced. | Not selected for routine work. Reopen only on a [reopen trigger](#reopening-done). |

The class is chosen before any task-level estimate. Ease, familiarity, a low
file count, or a good chance of closing a task quickly never lift a lower class
above a higher actionable one. Task priorities (`critical`, `high`, `medium`,
`low`) break ties inside a class; they do not override the class order.

### Actionable

A candidate is **actionable** when its owning document decides enough to
define a [First Vertical Slice](#initiative-and-slice-contract) with an
observable acceptance, its dependencies can be built now, and no open user
decision blocks it. A design that waits for evidence (for example "only if
the timing data shows …") is not actionable until that evidence exists. A
non-actionable candidate keeps its class; the selection records why it was
skipped and moves on.

### Implementation state and research

Implementation state says what behavior exists against the current scope;
research says whether the mechanism is still being investigated. A Done
implementation may have ongoing research: do not keep it Partial to express
that, and do not mark anything Done before its current behavior is
implemented and verified. Research is optional metadata, not a fifth class or
a second status machine.

### Overrides

Only a concrete reason overrides the default order:

1. A security vulnerability, data-loss risk, integrity failure, or dangerous
   behavior needing immediate mitigation.
2. A verified defect that blocks the active Initiative or makes the current
   product path unusable.
3. A dependency that must change for the selected higher-class work to be
   feasible.
4. An explicit user instruction, or concrete user feedback or a bug report
   about the item.

Record the reason in [`dev/now.md`](../../dev/now.md) or in the task. "This is
easy", "it is almost done", "tests fail somewhere unrelated", and "the Partial
list is long" are not overrides.

Work the active Initiative's approved scope already includes is not an
override: it is the Initiative.

### Reopening Done

A Done item becomes selectable again on an explicit request, user feedback, a
regression, a security or integrity issue, a changed dependency, or new
research evidence. Reopening returns it to the class its new gap belongs to.

## Tracker ownership

One owner per fact; the others link to it.

| File | Owns |
|---|---|
| [`dev/now.md`](../../dev/now.md) | Focus: at most one active Initiative, its slice queue, and the overrides in force. |
| [`dev/gaps.md`](../../dev/gaps.md) | Implementation reality: one of the four classes per component, with evidence. Not a work queue. |
| [`dev/tasks.md`](../../dev/tasks.md) | Execution: `Active` tasks for the Initiative, `Backlog`, and history. |
| `.agents/plans/` | The full plan of an Initiative that spans sessions; `now.md` points to it. |

`dev/gaps.md` uses exactly the four class names. Speculative ideas stay out of
it; an obsolete or superseded row is removed with a note, never marked Done to
clear the ledger. Each of its sections links the `docs/` pages that own its
design, and `python scripts/check_docs.py` fails when a page labelled Future
owns a Done row or a page with any other label owns no Partial or Done row
([status labels](../document-manifest.md#status-labels)). No tracker holds a
second status snapshot: the
[manifest](../document-manifest.md#one-owner-per-fact) names the owner of
each kind of fact.

## Work selection algorithm

The [select-work skill](../../.agents/skills/select-work/SKILL.md) runs this
order:

1. **Explicit request wins.** If the user named the task or outcome, follow
   it; never replace it with an automatically selected gap.
2. **Resume first.** Read `dev/now.md` and continue the next unfinished Slice
   of the active Initiative. Do not switch to an easier unrelated task. If it
   is blocked, name the real blocker (design, dependency, user decision, or
   environment) and resolve or report it rather than silently switching.
3. **Rank candidates.** With no active Initiative, read `dev/gaps.md`, the
   owning design documents, and the code. Take the highest class that has an
   [actionable](#actionable) candidate. Check each document's `Status` line,
   its Current/Future split, its decisions, and code evidence.
4. **Break ties inside a class only.** Prefer, in order: work that enables
   several capabilities; direct product or user value; a clear First Vertical
   Slice with observable acceptance; material risk reduction; feasible
   dependencies. Ease and near-completion are not tie-breakers. Keep observed
   feedback apart from assumed demand.
5. **Define one Initiative.** Record its outcome, why now, source gaps and
   designs, scope, non-goals, First Vertical Slice, a short slice queue
   ending with a review Slice (step 9), dependencies and blockers,
   verification evidence, feedback checkpoint, and exit criteria. A Slice produces an observable result or removes a concrete
   blocker; "continue improving X" is not a Slice. Ask the user to approve it.
6. **Research before coding undocumented needs.** For Not Yet Documented,
   inspect existing code and design, record evidence, options, constraints,
   and unknowns, then update the authoritative design. Stop once a bounded
   slice and its acceptance evidence are clear; do not polish specs
   indefinitely.
7. **Execute in sequence.** One Slice at a time. After verifying it, update
   `tasks.md`, `gaps.md`, and `now.md`, then continue with the next in-scope
   Slice without asking again for Initiative approval. Hard-rule approvals and
   material scope changes still need approval. A green suite proves only what
   it executes.
8. **Expose and learn.** Make the first useful slice exercisable, state what
   was verified and what was not, and ask for real user feedback where
   usefulness cannot be settled internally. Silence is not approval for
   expanded scope.
9. **Close on the outcome, after a review.** End the Initiative when its
   exit criteria are evidenced, not when every related gap is Done, and only
   once its review Slice is done: the Initiative's whole implementation, the
   diff from before its first Slice to its last merge, reviewed with the
   review-change skill, each verified finding fixed with a test seen failing
   first or deferred by the user. A slice's own checks prove what that slice
   ran; the review reads the slices together, where I-092's review found two
   interrupt races its slices had passed. Then set `now.md` to `None` and
   drop its queue. Leave optional refinements in their class.

## Initiative and Slice contract

| Concept | Definition | Complete when |
|---|---|---|
| Initiative | A cohesive capability investment with an approved outcome, scope, and exit criteria. | The capability outcome is observable and verified. |
| Slice | The smallest meaningful implementation or discovery step that advances an Initiative. Not the runtime's [Execution Slice](../core/execution-runtime.md). | Its own observable acceptance is met, or it is explicitly blocked or cancelled. |
| First Vertical Slice | The first end-to-end usable portion of a capability, crossing the boundaries it needs rather than isolated scaffolding. | A real user path exercises it and produces evidence. |
| Feedback checkpoint | A deliberate point where the capability is exposed for the user to evaluate. | Feedback is captured, or its absence recorded; scope is not silently expanded. |

### Approval

The user approves an Initiative's outcome, scope, non-goals, key behavior
boundaries, and planned slices once. Its slices then proceed without fresh
approval while they stay inside that scope. A new public API, persisted
schema, production dependency, file deletion or rename, migration guide,
security-boundary change, or material scope change still needs the approval
the [hard rules](../../AGENTS.md#hard-rules) require. When evidence
invalidates the plan, stop the affected slice, update the plan, and ask only
about the changed decision. An approved Initiative is not permission to change
arbitrary files or behavior.

## Acceptance checks

The flow works when all of these hold:

1. An unassigned session reads `dev/now.md` and resumes the active Initiative
   before selecting unrelated work.
2. With an actionable Design item and unrelated Partial items available, the
   Design item is selected.
3. With no actionable Design item, and both Not Yet Documented and Partial
   items available, Not Yet Documented research is selected.
4. A Not Yet Documented item is researched and specified before production
   implementation begins.
5. A Partial item preempts the default order only through an
   [override](#overrides), recorded.
6. An easy-to-finish Partial item does not displace the active Initiative.
7. A Done item is not selected for routine cleanup, but reopens on a defined
   trigger.
8. User-specified work takes precedence over automatic selection.
9. An approved Initiative's in-scope slices proceed without repeated approval,
   while hard-rule approvals stay enforced.
10. The first useful vertical slice is exposed for feedback before optional
    refinements are finished.
11. A Done implementation can coexist with ongoing research without being
    downgraded to Partial.
12. `dev/tasks.md` has no `done` or `cancelled` entries under `Active`.
13. `dev/now.md` holds at most one active Initiative and no stale queue after
    it completes.
14. The `improve-agents` approval boundary, security rules, and
    behavior-based verification stay intact.
15. `python scripts/check_agent_files.py` and
    `python scripts/check_markdown_links.py` pass, and the tracker checks have
    focused tests.
16. An Initiative closes only after its review Slice reviewed its whole
    implementation and each verified finding was fixed with a test or
    deferred by the user.

`scripts/check_agent_files.py` enforces the structural invariants (checks 12,
13, the `gaps.md` vocabulary, and that every queued Slice maps to a task); the
rest is reasoning by the agent and the user.

## Risks and safeguards

| Risk | Safeguard |
|---|---|
| Priority blocks necessary maintenance. | Explicit security, integrity, blocker, dependency, and user overrides. |
| Design work becomes endless. | A bounded First Vertical Slice; stop specifying once it is actionable. |
| Not Yet Documented becomes an idea dump. | Only accepted gaps; speculative ideas stay out of `gaps.md`. |
| Initiative approval becomes unlimited permission. | Scope, non-goals, and the hard-rule approvals stay in force. |
| Trackers duplicate each other. | [One owner per fact](#tracker-ownership). |
| Instructions consume too much context. | `AGENTS.md` stays short; procedure lives in the skill and policy here. |

## Related documents

- [Document Manifest](../document-manifest.md)
- [Project vision and roadmap](../vision/roadmap.md)
- [Development index](../../dev/INDEX.md)
- [Current Initiative](../../dev/now.md)
- [Implementation gaps](../../dev/gaps.md)
- [Project tasks](../../dev/tasks.md)
- [Agent instructions](../../AGENTS.md)
- [Agent directory guide](../../.agents/README.md)
- [select-work skill](../../.agents/skills/select-work/SKILL.md)
- [plan-change skill](../../.agents/skills/plan-change/SKILL.md)
