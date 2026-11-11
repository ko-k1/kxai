---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-11
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-012
- **Status**: approved (2026-11-11)
- **Outcome**: a split task lands all at once or not at all. Today a sub-task's change commits to the project as soon as it passes, so a parent that fails later leaves part of the change behind ("Committed by sub-tasks: …; nothing else of this task landed."). The first slice writes the design for landing a parent's change and its children's as one commit; later slices build it.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-008's skipped candidates still hold; rechecked 2026-11-11: the Spawn conditions row is stale, AO2 owns that decision). Among Partial gaps this is the one with an integrity cost: a failed delegation can still change the repository, and the user is told only afterwards. It sits under AO4 and blocks a clean answer for AO6's completion (a task is complete only when its criteria and verification hold, yet part of it lands before it is complete). The design page names the gap but not a mechanism, so the first slice is design, with no production code.
- **Source gaps**: [AO4 authority protocol](gaps.md#adaptive-orchestration-adr-0013) ("one commit for a parent and its children"); owning page [adaptive orchestration](../docs/core/adaptive-orchestration.md#what-exists-today), with the [repository model](../docs/core/repository-model.md) and [consistency model](../docs/core/consistency-model.md) for commits and overlays.
- **Scope**: S1, design only: evidence (how children commit today, the parent's overlay, the warm validation slot, stale-read checks, the report), options (children commit into the parent's overlay; children stage and the parent commits; keep per-child commits and roll back on parent failure), constraints, unknowns, and a recommended First Vertical Slice with observable acceptance, in the adaptive orchestration page; the gaps row.
- **Non-goals**: crash-atomic multi-file commits; merge conflict resolution; coordinator steps' commits (separate steps today) unless the design shows they need the same answer; any code in S1.
- **Decisions**: accepted 2026-11-11 by the user, all as recommended: option B for implementer sub-tasks first, coordinator steps in a later slice; a staged sub-task ends `Merged` with a line saying it was staged; a failed parent's retry re-runs its children ([decisions](../docs/core/adaptive-orchestration.md#decisions-accepted-2026-11-11)).
- **First Vertical Slice**: S1, the design with a recommended option and the build slice's acceptance.
- **Dependencies**: none.
- **Verification**: `python scripts/check_markdown_links.py`; the design cites code lines for each claim about today's behavior.
- **Feedback checkpoint**: after S1, you choose the option to build.
- **Feedback**: S1 written 2026-11-11 ([design](../docs/core/adaptive-orchestration.md#one-commit-per-split-task-design)); the user approved option B and the three recommended decisions on 2026-11-11. S2 verified live 2026-11-11 (T-100); the user approved S2 as built (report line and `Merged` label included). S3 verified live 2026-11-11 (T-101); awaiting your feedback, the last exit criterion.
- **Exit criteria**: a delegated task with a sub-agent that fails after its child passed leaves the repository unchanged, shown live; design page and gaps row updated; feedback recorded.
- **Skipped candidates**: I-008's Design and Not Yet Documented candidates, as recorded there. Partial runners-up: chat stale reads in the TUI and GUI task details (clear, small user value), the audit record for a link escape (narrow), outside edits (a file watcher needs a new production dependency), merge conflict resolution (no design), runtime mode escalation (AO6c, prose only), routing by cost (no design), a failed-append counter and journal task lookups without a scan (low user value), and the rate-limiting leftovers (deferred by I-010).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The adaptive orchestration page holds a design for one commit per split task: today's behavior with code citations, at least three options with trade-offs, unknowns, and a recommended build slice with observable acceptance. | T-099 | done |
| S2 | A scratch daemon where an implementer's sub-task passes and the parent then fails validation on its own file: the project's files are unchanged, the journal has no `CommitAccepted` for the sub-task, and the report says nothing landed; with a passing parent, both files land in one commit. | T-100 | done |
| S3 | Coordinator steps land as one commit: a split task whose later step fails leaves the project unchanged. | T-101 | done |

## Last closed

I-011 (elevated-risk criteria review) closed 2026-11-11 on its exit
criteria. S1 (T-098): elevated-risk tasks that state acceptance criteria get
the independent review before they merge; a criterion found unmet on a
quoted line sends the change back; the report shows the review's verdict;
low-risk tasks and tasks without criteria make no review call. Verified on
the offline benchmark and in a scripted live delegation against the stub
model; a real model was not run. Feedback 2026-11-11: the user approved.
Deferred: reviewing low-risk tasks, system (not model) criteria checks, and
the completion gate for elevated-risk tasks, in the AO6 and AO7 rows.

## Overrides in force

None
