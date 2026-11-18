---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-18
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-032
- **Status**: approved
- **Outcome**: a delegated task's acceptance criteria that name something koteli can check itself (a test that must pass, a command that must succeed, a file or public item that must or must not exist) are checked by the system after validation, at every risk level, and each result counts toward the task's verification state; a criterion the system cannot check stays with the model reviewer where one runs, and is reported unchecked where none does.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the work comes from the Partial class; the user approved it on 2026-11-18. There every remaining row needs a design slice first. This one enables the most: low-risk tasks get their criteria checked at all, the completion gate and `VERIFIED` rest on system evidence rather than a model's rating, and the evaluation numbers (AO8) gain a criteria count. It is also the project's first rule applied to completion: deterministic parts belong to the system. Today criteria are only rated `met`/`unmet`/`unclear` by a model, and only for high-risk tasks and elevated-risk tasks that state them ([adaptive orchestration](../docs/core/adaptive-orchestration.md#integrity-and-verification)).
- **Source gaps**: [Evidence-based completion (AO6)](gaps.md#adaptive-orchestration) (Partial; missing: checking acceptance criteria of low-risk tasks and by the system rather than a model). Owning pages: [adaptive orchestration](../docs/core/adaptive-orchestration.md#integrity-and-verification) and the [verification model](../docs/semantic/verification-model.md#result-states). Code: the `run_coding_task` brief (AO1), `koteli_core::verification`, `reviewer::reviews` and `ReviewingPipeline` (AO7a).
- **Scope**:
  - S1 (design, docs only): a design section on the adaptive-orchestration page: the evidence (what form criteria take in `run_coding_task` today and in the recorded runs' briefs; which checks the validation pipeline already runs and records), the options (criterion kinds stated in the `run_coding_task` schema, a wire change; recognising checkable forms in today's free-text criteria; leaving criteria to the model reviewer and dropping the gap's wording), how a checked, failed, or uncheckable criterion maps to the result states, what runs where (sandbox, container, time bounds), the unknowns, and a recommendation with the build slices it implies.
  - S2 onward (build): the slices S1 recommends, each one criterion kind or one state mapping, each added to this queue only after the user accepts S1.
- **Non-goals**: the `UNKNOWN`, `CONFLICT`, and `STALE` states; re-evaluation triggers from progress or budget; changing the model reviewer or the high-risk refusal of a delegation without criteria; any model judgment in the new checks.
- **Decisions to make**: none open: the user accepted S1's four recommended decisions on 2026-11-18 (fixed forms in the criterion strings, prose criteria leave the state as today, an unmet criterion rejects the change, forms `test:`, `file:`/`no file:`, `pub:` with no command form).
- **First Vertical Slice**: S1: the design section, which a reader can check against the code it cites, with a recommendation the user accepts or changes.
- **Dependencies**: none for S1. Build slices reuse the validation pipeline's sandbox and the code graph's public items (I-031 S2); S1 says whether they suffice.
- **Verification**: S1: `check_docs.py` and `check_markdown_links.py`, with each code fact the design cites checked against the code (file and symbol). Build slices: a test seen failing first per criterion kind, the focused `cargo test`, the full gate, and a checked criterion seen in `task status` and the delegation report on a scratch daemon ([live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md)).
- **Feedback checkpoint**: after S1 (the design and its recommendation).
- **Exit criteria**: S1 accepted, and each criterion kind it recommends building is built and seen live, or recorded as left to the model with the reason; docs and gaps rows updated; feedback recorded.
- **Deferred**: CLI `allow_destructive` parity (offered at I-030 and I-031, not chosen; I-022); the journal's failed-append counter and scan-free task lookups; the rate-limit config key; escalation driven by spend; the `Specialized` tier; I-031's remaining items as recorded under Last closed.
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) still waits on evidence: both recorded runs had at most 2 steps per plan. The rest are as I-017 recorded them and I-028, I-030, and I-031 rechecked; since then only the model-router page changed, and it owns no Design row.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model; no consumer of priority).
  - Partial: each remaining row needs a design first, and each enables less than this one: the journal's failed-append counter and scan-free lookups (one metric and one lookup path), the rate-limit config key (one setting), spend-driven escalation and routing by cost (no recorded run shows a wrong-cost choice), CLI `allow_destructive` parity (offered twice, not chosen), and the rest unchanged from I-028's list.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The adaptive-orchestration page has a design section for system-checked acceptance criteria: evidence with code citations, options, the result-state mapping, where checks run, unknowns, a recommendation; doc checks pass; the user accepts or changes the recommendation. | T-155 | done |
| S2 | The `test:` form, the `Criteria` check and its state mapping, the report line, and the tool description: tests seen failing first; on a scratch daemon `task status` shows `Criteria` passed for a test the stub writes and failed, with a retry, for a name no test has; gate passes. | to create | pending |
| S3 | The `file:`, `no file:`, and `pub:` forms: tests seen failing first; each seen met and unmet in `task status`; gate passes. | to create | pending |
| S4 | The reviewer leaves system-checked criteria out, and an elevated-risk change with only checkable criteria is not reviewed: tests seen failing first; gate passes. | to create | pending |

## Last closed

I-031 (the complexity score measures the design's missing factors) closed
2026-11-18 on its exit criteria. S1 (T-150) designed the four factors and
the 0.80 threshold; the user accepted the recommendation unchanged. S2
(T-151) added `public API` with rebalanced weights, S3 (T-152) `coverage
gap`, S5 (T-154) a retry's `lines changed` and `public API break`, each
seen in `task status` on a scratch daemon except `public API break`
(covered by tests; the stub only appends lines). S4 (T-153) has the
completion gate ask a human about a change scoring 0.80 or more below
`VERIFIED`; its live sight is UNVERIFIED (0.80 needs a build-file target
the stub cannot edit). The architecture-decision factor was dropped as
already counted by other factors. Feedback: after S1 the user said "accept
the recommendation, start the first build slice", with no change asked.
Deferred: non-Rust targets' structure in the score; the `Specialized`
tier; CLI `allow_destructive` parity (I-022); I-029's and I-028's
deferrals as I-030 recorded them.

## Overrides in force

None
