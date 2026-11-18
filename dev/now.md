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

- **ID**: I-033
- **Status**: approved
- **Outcome**: a task's verification state also says when its evidence has gone stale (a later commit changed what it was verified on), conflicts (a review finding both sides ground), or is unknown (a check ran but gave no verdict), using the verification model's `STALE`, `CONFLICT`, and `UNKNOWN`, derived by the system from recorded facts, so `VERIFIED` stops meaning "verified once, whatever happened since".
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the work comes from the Partial class; every Partial row needs a design first, and this one enables the most: the completion gate, the delegation report, `task status`, and the clients all read the state, and re-evaluation triggers (AO6's other missing part) need a state that can change after a merge. Today a merged task's `VERIFIED` never changes: stale-read notices reach only running tasks (`notify_stale_reads`, `crates/core/src/runtime/outcome.rs`); a contested review finding is a skipped `ReviewDispute` check, so it reads as plain `PARTIAL`; and a check stopped at its limit ("not a verdict on the change") reads like a disabled one. The user approved the next Initiative in advance on 2026-11-18 ("approve next").
- **Source gaps**: [Evidence-based completion (AO6)](gaps.md#adaptive-orchestration) (Partial; missing: `UNKNOWN`/`CONFLICT`/`STALE`, other re-evaluation triggers). Owning pages: the [verification model](../docs/semantic/verification-model.md#result-states) (the states) and [adaptive orchestration](../docs/core/adaptive-orchestration.md#what-exists-today) (AO6 as built). Code: `koteli_core::verification::assess`, `koteli_core::dispute`, the task record's checks (`crates/core/src/execution/task_record.rs`), `TaskSummary::verification` (`crates/protocol/src/task.rs`).
- **Scope**:
  - S1 (design, docs only): a design section on the verification-model page: for each of `STALE`, `CONFLICT`, and `UNKNOWN`, the facts the system records today that could decide it, the options, its place in the weakest-first order, what reads it (gate, report, `task status`, clients) and what changes for them, the wire and persisted effects (the state is a string on the wire; whether a stale mark is persisted), and the unknowns; it ends with a recommendation and the build slices it implies.
  - S2 onward (build): the slices S1 recommends, each one state, each added to this queue only after the user accepts S1.
- **Non-goals**: `SUPERSEDED`; claim-level or semantic-world verification; re-running checks automatically when a task goes stale; re-evaluation triggers from progress or budget; any model judgment in deriving a state.
- **Decisions to make**: the user accepted S1's four recommended decisions on 2026-11-18 ("accept your recommendation"); S4's optional task-record field and optional `verification_detail` wire field approved by the user on 2026-11-18 ("Approve both"); plan: [S4 plan](../.agents/plans/2026-11-18-verification-stale.md).
- **First Vertical Slice**: S1: the design section, which a reader can check against the code it cites, with a recommendation the user accepts or changes.
- **Dependencies**: none for S1. Build slices may use the code graph's file dependents, which stale-read notices already use.
- **Verification**: S1: `check_docs.py` and `check_markdown_links.py`, with each code fact the design cites checked against the code. Build slices: a test seen failing first per state, the focused `cargo test`, the full gate, and the state seen in `task status` on a scratch daemon.
- **Feedback checkpoint**: after S1 (the design and its recommendation).
- **Exit criteria**: S1 accepted, and each state it recommends building is built and seen in `task status`, or recorded as not derived with the reason; docs and gaps rows updated; feedback recorded.
- **Deferred**: whether real delegating models write I-032's criterion forms (needs a paid run); the journal's failed-append counter and scan-free task lookups; the rate-limit config key; escalation driven by spend; CLI `allow_destructive` parity (offered at I-030 and I-031, not chosen); the `Specialized` tier.
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) still waits on evidence (no recorded plan had more than 2 steps). The rest are as I-017 recorded them and later Initiatives rechecked; since I-031 only the adaptive-orchestration and model-router pages changed, and neither owns a Design row.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model; no consumer of priority).
  - Partial: each needs a design first and enables less: the journal's failed-append counter and scan-free lookups (one metric, one lookup path), the rate-limit config key (one setting), spend-driven escalation and routing by cost (no recorded run shows a wrong-cost choice), AO8's re-plan numbers (need a paid run), CLI `allow_destructive` parity (offered twice, not chosen), and the rest unchanged from I-028's list.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The verification-model page has a design section for `STALE`, `CONFLICT`, and `UNKNOWN`: evidence with code citations, options, order, readers, wire and persisted effects, unknowns, a recommendation; doc checks pass; the user accepts or changes the recommendation. | T-159 | done |
| S2 | `UNKNOWN` and the new order (`FAILED` < `CONFLICT` < `UNVERIFIED` < `UNKNOWN` < `PARTIAL` < `VERIFIED`): a skipped check whose run timed out gives `UNKNOWN`; tests seen failing first; a scratch-daemon task whose `Tests` hits its limit shows `UNKNOWN` in `task status`; gate passes. | T-160 | done |
| S3 | `CONFLICT` from a recorded `ReviewDispute` check: tests seen failing first; seen in `task status` for a contested finding; gate passes. | T-161 | done |
| S4 | `STALE` as an overlay in `task status` and `task list` from the committed files' hashes the task record keeps (its optional field asked first): tests seen failing first; seen on a scratch daemon after a later change rewrites the task's file; gate passes. | T-162 | in_progress |

## Last closed

I-032 (the system checks the acceptance criteria it can) closed
2026-11-18 on its exit criteria. S1 (T-155) designed it; the user
accepted the four recommended decisions ("accept"). S2 (T-156, #311) added
`test: <name>` and the soft `Criteria` check, S3 (T-157, #312) `file:`,
`no file:`, and `pub: <file>::<item>`, each seen met and unmet in
`task status` on a scratch daemon. S4 (T-158) leaves system-checked
criteria out of the independent review; its live sight is UNVERIFIED (the
stub cannot write an elevated-risk file or log a reviewer prompt), covered
by tests. S3 decided `file:` and `pub:` in the validation pipeline with an
injected Rust item reader instead of the design's wrapper pipeline, so
every outcome lands in one check. Feedback: after S1 the user said
"accept", with no change asked. Deferred: whether real delegating models
write the forms (no real run since; the design's first unknown); the
`UNKNOWN`, `CONFLICT`, and `STALE` states; criteria forms for non-Rust
projects beyond `file:`; I-031's deferrals (non-Rust targets' structure in
the score, the `Specialized` tier, CLI `allow_destructive` parity) and
I-029's and I-028's as I-030 recorded them.

## Overrides in force

None
