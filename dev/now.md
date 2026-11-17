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

- **ID**: I-029
- **Status**: approved
- **Outcome**: a worker that reads a large target in many ranges no longer goes over its token budget on re-sending those reads ([plan](../.agents/plans/2026-11-17-read-chains.md)): the re-sent share measured on a real read chain, Option 2 of the [large-target design](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design) (a superseded `read_file` result becomes a one-line stub) accepted or declined on it, and built if accepted.
- **Why now**: Option 2's recorded condition is met. I-027 deferred it "until a real run shows long read chains", and the 2026-11-17 Kilo run (`cohere/north-mini-code:free`, task set 2, after T-142) shows them: in *split retry charged its children* the worker read its one outlined target 13 times in 14 calls and went over the budget at 218,947 tokens, in all 3 repeats; 10 of the run's 12 budget failures followed 7 to 13 reads of outlined targets. Budget failures are what still keep [Evaluation (AO8)](gaps.md#adaptive-orchestration) (Partial) from its re-plan and staged-work numbers on a cheap model, since no attempt lives long enough to retry. The other Partial candidates are unchanged from I-028's skips (each needs a design first); Design and Not Yet Documented as I-028 recorded them, rechecked 2026-11-17 (since I-028 only the adaptive orchestration, error handling, architecture, and testing strategy pages changed, and S6 still waits: the Kilo run's splits were at most 2 steps).
- **Source gaps**: [Evaluation (AO8)](gaps.md#adaptive-orchestration) (Partial, blocked by budget failures); [Code worker agent](gaps.md#agent-hierarchy) (Done; Option 2 refines it). Owning page: [worker agent](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design).
- **Scope**:
  - S1 (offline, measurement and recommendation): replay the read chain the live run showed, 13 `read_file` windows of one 157 KB outlined target in 14 turns, through the real worker and I-027's billing script; record per turn the billed tokens split into system and tools, outline, assistant, new and re-sent tool results, and what Option 2 would bill with overlapping and with disjoint ranges; write the numbers and a recommendation into the design page.
  - S2 (if the user accepts Option 2): before each model turn, a `read_file` result whose range a later read or edit of the same file covers is sent as one line naming the file and range; a checkpoint saves it as sent; tests seen failing first; the offline benchmark gains a long-read-chain scenario whose billed tokens fall.
  - S3 (docs): the design page records what was built and measured; the gaps rows follow.
- **Non-goals**: Options 3 and 4 (charging cached input apart, growing the budget); changing the outline or its 32 KiB threshold; another live run (the user closed live testing 2026-11-17; a re-check on a real model is the user's call after S2).
- **Decisions to make**: (the user) after S1, accept or decline Option 2. Approved by the user 2026-11-17.
- **First Vertical Slice**: S1: the measured re-sent share of a 13-read chain, turn by turn, in the design page.
- **Dependencies**: none; S1 and S2 are offline.
- **Verification**: S1 by the measurement command and its output, verbatim. S2 by tests seen failing first, the offline benchmark's scenario before and after, the full gate, and Clippy on the newest stable. S3 by the docs checks.
- **Feedback checkpoint**: after S1 (the numbers and the recommendation, before any code).
- **Exit criteria**: Option 2 declined on S1's numbers, or built with a long read chain shown to bill less offline; feedback recorded.
- **Deferred**: a real-model re-check (the user's call); the 2 × `400` "content items of type 'thinking' must be followed by content items of type 'text'" the Kilo run hit (a separate defect, not investigated); I-028's deferrals below.
- **Skipped candidates**: as Why now records.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A 13-read chain on a large outlined target, measured turn by turn with the re-sent share and Option 2's estimate, in the design page with a recommendation. | T-143 | done |
| S2 | (accepted by the user 2026-11-17, with Option 6) A superseded `read_file` result is sent as a one-line stub; the benchmark records each outlined read's range and the lines read again; tests seen failing first; the long-read-chain benchmark scenario bills less; gate passes. | T-144 | done |
| S3 | The design page and gaps rows record what was built and measured. | to create | pending |

## Last closed

I-028 (a paid task set 2 replay reads re-plans, staged work, push-backs,
and outline reads) closed 2026-11-17 on the user's word ("close current
actual llm test"), with its exit criterion unmet: no retry finished on a
real model. S1 (T-138, #288) added the four signals to the scorecard; S2
(T-139, #289) ran it on Mistral, where the provider failed 34 of 71
attempts; S2b (T-140, #290) kept the failed tasks' messages; S3 (T-141,
#291) recorded the run and answered the four questions
([recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2)).
T-142 (#292) fixed a defect the Kilo gateway exposed: a burst of more than
64 stream events failed the call (6 of 28 attempts). On Kilo's free
`cohere/north-mini-code` after it, 0 of 18 runs merged: 16 of 48 attempts
hit Kilo's free usage limit, 12 went over the token budget after long
read chains, 2 got a provider `400`; push-backs held 2 of 2. The heavier
`nvidia/nemotron-3.5-super-vl:free` run was stopped by the user.
Deferred: re-plan and staged-work numbers (a model and provider that let
retries finish); S6 and staged-work retention (no numbers); whether a
real worker finds a definition past a cut outline; I-024's deferrals
(trends across runs, threshold tuning, the TUI and GUI complexity
display, one shared `allow_destructive` resolution, Podman).

## Overrides in force

None
