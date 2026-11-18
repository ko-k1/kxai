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

- **ID**: I-034
- **Status**: approved (by the user 2026-11-18: "Approve")
- **Outcome**: a delegated task that is failing without progress, or running out of its budget, is re-evaluated by the system instead of spending its remaining retries the same way: the runtime records progress and budget facts per attempt, a deterministic rule decides when they trigger a re-evaluation, and what follows (re-plan, escalation of the mode, or asking the delegating human) is logged, shown in `task status`, and named in the delegation report.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the work comes from the Partial class, where every row needs a design first. This one is AO6's last missing part after I-033 ("other re-evaluation triggers (progress, budget) and escalation"), and enables the most: escalation to Full Orchestrated, more than one re-plan per task, and spend-aware routing all need a trigger to start from. Today the only triggers are a sub-task's failed checks naming another step's target (`koteli_core::re_evaluation::missed_coupling`) and changed files raising risk (AO6d); a Single task that fails the same check on every attempt retries until `RetryExhausted`, and the [runtime adaptation](../docs/core/adaptive-orchestration.md#runtime-adaptation) rules (Single → Small Multi-Agent or Full Orchestrated, cautious downgrades) are not built.
- **Source gaps**: [Evidence-based completion (AO6)](gaps.md#adaptive-orchestration) (Partial; missing: other re-evaluation triggers (progress, budget) and escalation) and [Policy engine and mode selection (AO2)](gaps.md#adaptive-orchestration) (the policy decides once). Owning page: [adaptive orchestration](../docs/core/adaptive-orchestration.md#runtime-adaptation). Code: `koteli_core::re_evaluation`, the coordinator's re-plan, the runtime's retry path and per-attempt timing and usage (`TaskTiming`, `AttemptUsage`), the task budget (`max_tokens`, `max_duration_secs`, `max_retries`).
- **Scope**:
  - S1 (design, docs only): a design section on the adaptive-orchestration page: which progress and budget facts the runtime records today per attempt (checks, failed check names across attempts, tokens and time spent against the budget) and which it would have to add; candidate trigger rules and their false-positive risks; what each trigger may do (re-plan once more, escalate Single → Small Multi-Agent or Full Orchestrated, stop early and ask) and the downgrade rule; readers (`task status`, the delegation report, the clients) and wire or persisted effects; unknowns; a recommendation and the build slices it implies.
  - S2 onward (build): the slices S1 recommends, each added to this queue only after the user accepts S1.
- **Non-goals**: model judgment in deciding a trigger (the rule is deterministic; a model may only propose groups, as the gateway does today); downgrades that skip mandatory verification; spend-driven model routing; staleness through code-graph dependents; re-running a merged task.
- **Decisions to make**: after S1, which triggers and actions to build; any persisted or wire change needs its own yes ([compatibility](../.agents/rules/compatibility.md)).
- **First Vertical Slice**: S1: the design section, checkable against the code it cites, with a recommendation the user accepts or changes.
- **Dependencies**: none for S1. Build slices use the existing re-plan path and the scripted stub of [live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md).
- **Verification**: S1: `check_docs.py` and `check_markdown_links.py`, with each code fact the design cites checked against the code. Build slices: tests seen failing first, focused `cargo test`, the full gate, and the trigger seen firing on a scratch daemon (logged, in `task status`, in the report).
- **Feedback checkpoint**: after S1 (the design and its recommendation). Recorded 2026-11-18: the user accepted the recommendation unchanged ("P + B1 + B2"; P ends as `RetryExhausted` with text, no new failure kind).
- **Exit criteria**: S1 accepted, and each trigger it recommends is built and seen firing live, or recorded as not built with the reason; docs and gaps rows updated; feedback recorded.
- **Deferred**: I-033's deferrals (staleness through dependents; records before S4 never going stale); whether real delegating models write I-032's criterion forms (needs a paid run); the journal's failed-append counter and scan-free task lookups; the rate-limit config key; CLI `allow_destructive` parity (offered at I-030 and I-031, not chosen); the `Specialized` tier.
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) still waits on evidence (no recorded plan had more than 2 steps). The rest are as I-017 recorded them and later Initiatives rechecked; since I-033's proposal only the adaptive-orchestration, execution-runtime, and verification-model pages changed, and only in AO6's and the task record's current state, which own no Design row.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model; no consumer of priority).
  - Partial: merge-conflict resolution in commit proposal and merge (direct value, but a conflicting change is already rejected and retried, and no recorded run shows one); the rest as I-033 recorded them.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The adaptive-orchestration page has a design section for progress and budget re-evaluation triggers and escalation: evidence with code citations, trigger options and their risks, actions and the downgrade rule, readers, wire and persisted effects, unknowns, a recommendation; doc checks pass; the user accepts or changes the recommendation. | T-163 | done |
| S2 | P: two consecutive rejected attempts on the same model failing the same checks with the same messages stop the retries; the task ends `RetryExhausted` and the log, `task status`, and the report say retries stopped early and why; tests seen failing first; seen on a scratch daemon with a stub that fails the same check twice; gate passes. | to create | pending |
| S3 | B1: an attempt that crosses 80 % of its token budget gets one message saying what it spent and what is left; logged and visible in the attempt's record or log; tests seen failing first; seen on a scratch daemon; gate passes. | to create | pending |
| S4 | B2: a retry whose time or tokens left are below the cheapest earlier attempt is refused before any model call, saying both numbers; tests seen failing first; seen on a scratch daemon; gate passes. | to create | pending |

## Last closed

I-033 (a task's verification state says when its evidence is stale,
conflicting, or unknown) closed 2026-11-18 on its exit criteria. The user
approved it in advance ("approve next"); S1 (T-159) designed it and the
user accepted the four recommended decisions ("accept your
recommendation"). S2 (T-160, #316) added `UNKNOWN` for a check that ran
out of time, S3 (T-161, #317) `CONFLICT` for a contested review finding,
S4 (T-162) `STALE` for a merged task whose committed file changed since,
from the files and hashes its record now keeps (optional `committed`
field and optional `verification_detail` wire field, both approved
2026-11-18). Each was seen in `task status` on a scratch daemon; the GUI
detail is UNVERIFIED (no window here). Feedback: after S1 the user
accepted unchanged. Deferred: staleness through code-graph dependents;
re-evaluation triggers from progress or budget; records written before
S4 carry no committed files, so those tasks never go stale; I-032's
deferrals (whether real models write the criterion forms) and earlier
ones as recorded at I-032.

## Overrides in force

None
