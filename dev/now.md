---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-17
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-031
- **Status**: approved
- **Outcome**: a task's complexity score measures what the design says it should (lines changed, an architecture decision, a public-API break, a test coverage gap) where koteli can measure them deterministically, so tier routing stops sending a large public-API or untested change to the `fast` profile because only its file count was small.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the work comes from the Partial class. The user chose this one on 2026-11-18 over CLI `allow_destructive` parity. It was deferred at I-030 as "needs a design slice". Tier routing ([model router](../docs/operations/model-router.md#what-exists-today)) already picks a task's model from this score, and the score is now visible in every client (I-030), so a missing factor is visible as a wrong tier.
- **Source gaps**: [Complexity scoring](gaps.md#model-router) (Partial; missing: lines changed, architecture decision, public-API break, coverage gap) and [Model tier definitions](gaps.md#model-router) (the design's "above 0.8, Powerful plus human review" is not built). Owning page: [model router](../docs/operations/model-router.md#complexity-scoring). Code: `koteli_core::task_complexity::score` over `ComplexityInputs`, called from `ApplicationBehaviorFactory::complexity` (`crates/application/src/agent/factory.rs`) and the daemon's task planning (`crates/application/src/daemon/tasks.rs`).
- **Scope**:
  - S1 (design, docs only): a design section on the model-router page: for each missing factor, the evidence (what the factory knows before an attempt, and what a rejected attempt's written files add, as risk already uses them), the options (a pre-change proxy from the code graph and target files; a re-score from the rejected attempt's change; leave unmeasured and drop from the design), the weights rebalanced to sum to 1 with the effect on recorded plans' tiers, the ≥0.8 human-review threshold, and the unknowns. It ends with a recommendation and the build slices it implies. It also fixes the page's stale Limits line, which still says the TUI and GUI do not show the score.
  - S2 onward (build): the slices S1 recommends, each one factor or one threshold, each added to this queue only after the user accepts S1.
- **Non-goals**: the `Specialized` tier; confidence- or spend-driven escalation; routing by cost; any judgment by a model (the score stays deterministic); new wire fields beyond the factor list `plan.complexity` already carries.
- **Decisions to make**: (the user) approve this Initiative; after S1, choose the options per factor.
- **First Vertical Slice**: S1: the design section, which a reader can check against the code it cites, with a recommendation the user accepts or changes.
- **Dependencies**: none for S1. Build slices may need the code graph's public-item and test-reference data; S1 says whether those exist.
- **Verification**: S1: `check_docs.py` and `check_markdown_links.py`, with each code fact the design cites checked against the code (file and symbol). Build slices: a scoring test seen failing first per factor, the focused `cargo test`, the full gate, and the factor seen in `koteli-cli task status` on a scratch daemon.
- **Feedback checkpoint**: after S1 (the design and its recommendation).
- **Exit criteria**: S1 accepted, and each factor it recommends building is built and seen in `task status`, or recorded as unmeasured with the reason; docs and gaps rows updated; feedback recorded.
- **Deferred**: CLI `allow_destructive` parity (offered, not chosen; I-022); the `Specialized` tier; I-029's and I-028's deferrals as recorded under Last closed.
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) still waits on evidence: both recorded runs had at most 2 steps per plan. The rest are as I-017 recorded them and I-028 and I-030 rechecked; since I-030's proposal only the model-router page changed, and only to say the TUI and GUI show the score.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model; no consumer of priority).
  - Partial: CLI `allow_destructive` parity (no design decides whether `chat` and `ask` read the files, and it loosens a scriptable command; offered, not chosen); the rest unchanged from I-028's list (each needs a design first).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The model-router page has a design section for the four missing factors and the ≥0.8 threshold: evidence with code citations, options, weights, unknowns, a recommendation; the stale Limits line fixed; doc checks pass; the user accepts or changes the recommendation. | T-150 | done |
| S2 | The new weights and the `public API` factor (files in other crates that name a target): a scoring test and a graph test seen failing first; `task status` on a scratch daemon shows `public API`; gate passes. | T-151 | in_progress |
| S3 | The `coverage gap` factor (target files with no test module that no test code calls): tests seen failing first; seen in `task status`; gate passes. | to create | pending |
| S4 | The completion gate asks a human for a change scoring 0.80 or more below `VERIFIED`, naming the score: tests seen failing first; gate passes. | to create | pending |
| S5 | A rejected attempt's lines changed and public-API break raise its retry's score: tests seen failing first; seen in `task status` on a retry; gate passes. | to create | pending |

## Last closed

I-030 (the TUI and GUI show a task's complexity score) closed 2026-11-18
on its exit criteria. S1 (T-148, #301) added a `Complexity:` line under
`Plan:` in the TUI task detail, seen live in the real `koteli` on a stub
daemon as `Complexity: 0.08 fast: files 1 (+0.03), new work 1 (+0.05)`.
S2 (T-149) added the same row to the GUI task detail through
`koteli_gui::model::plan_rows`; its live sight is UNVERIFIED (GPUI cannot
open a window under Xvfb, and the user's own display was not used).
Feedback: after S1 the user said "approve P33 and P34, start S2", with no
change asked. Deferred: `koteli-cli chat` and `ask` resolving
`allow_destructive` from the same three `koteli.toml` layers as the TUI
(I-022); more complexity factors (needs a design slice); the `Specialized`
tier; I-029's deferrals (Option 5, a real-model re-check) and I-028's
(re-plan and staged-work numbers, S6, staged-work retention, I-024's
deferrals). The provider `400` I-029 listed was fixed by T-146.

## Overrides in force

None
