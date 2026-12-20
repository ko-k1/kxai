# I-103: koteli's time and tokens meet pi's

Status: approved — 2026-12-20 (the user: "yes")

## Goal

On the parity scenarios, koteli takes no more time and no more tokens than
pi, and keeps every outcome it has. The user's verdict on the
[comparison of 2026-12-20](../../docs/quality/parity-baseline.md#comparison-of-2026-12-20)
was "comprare pi, still not enough". koteli had the best outcomes there
(29 PASS, 1 PARTIAL, no FAIL), but pi was faster on 25 of 30 scenarios and
used 994k tokens to koteli's 2,140k.

## Evidence

From that batch (`~/.cache/koteli-runs/2026-12-19-i102-s2-lmstudio/`,
koteli at `33b5a8a9`, LM Studio `qwen4-35b-a3b`):

- Totals over P1–P30: koteli 6,538 s and 2,140k tokens; pi 4,870 s and
  994k. koteli made 337 tool calls to pi's 281.
- Requests: koteli's largest P1 request was 3,536 tokens to pi's 2,086,
  and the median scenario's largest 5,619 to 4,810. pi offers four tools
  (read, write, edit, bash). koteli offers eleven on a default turn
  (I-098 S2).
- The token gap is 1,146k. Two scenarios make 712k of it:
  - P27 (a broad question): 544k to pi's 85k. koteli made 27 calls
    (10 `grep_code`, 14 `bash`) to pi's 11, with one request at 28,983
    tokens.
  - P12 (greenfield): 355k to 103k. koteli's result passed the rubric,
    a Rust workspace with tests; pi's was PARTIAL, with no tests.
- koteli was faster on P5, P14, P15, P16, and P19.
- P28 is slower by the user's choice: one change agent at a time on a
  local model (ADR-0024 Decision 5). Changing that needs the user.

## Method

The reset's rule ([justify against the reference harnesses](2026-12-06-agentic-core-reset.md)):
each change on the model's path names how pi, opencode, Claude Code, and
Codex meet the same need, and the measured gap it closes. The work is
measured first and built second.

## Scope

| Slice | Observable acceptance |
|---|---|
| S1, where the tokens go | For P1, P6, P11, P13, P27, and P12, koteli's and pi's requests are broken down from their kept sessions: system prompt, tool definitions, tool results, and history, per call. The breakdown names the parts that make up the gap, and each fix it proposes is set against how pi and opencode do the same thing. Written to the plan, with the user's pick recorded. |
| S2 onward | The user's picks, one Slice each. Each is shown on a scenario by a before-and-after measurement, and by a test seen failing first where it changes behavior. |
| Rerun | koteli and pi on P1–P30 on LM Studio, one run each, against the comparison of 2026-12-20; P12 judged by the rubric. |
| Review | review-change over the Initiative's whole diff. Each verified finding is fixed with a test seen failing first, or deferred by the user. |

## Non-goals

- Lower outcomes: a cut that turns a PASS into a PARTIAL or FAIL is not
  kept.
- Changing P28's one agent at a time, unless the user decides it.
- New scenarios, or a scenario's words or checks changed after its
  results are seen.

## Approvals needed

- This Initiative, which covers the live model calls in S1 and the rerun.
- The target: no more time and tokens than pi over P1–P30 is what this
  plan proposes. The user can set it lower.
- On the ask-first list, asked at the time with each item's cost: a tool
  removed from the default turn, or a tool's wire shape changed.

## Feedback checkpoint

After S1, the user picks which fixes to build, recorded here in their
words. After the rerun, the user judges again.

## Exit criteria

- S1 and the picked Slices are done.
- The rerun shows koteli's P1–P30 time and tokens at or under pi's, with
  no scenario's outcome lower than in the comparison of 2026-12-20, or the
  user accepts what it shows.
- The review is done.

## Progress log

- 2026-12-20: proposed, after the user's verdict on I-102.
- 2026-12-20: approved by the user ("yes"), with matching pi's time and tokens over P1–P30 as the bar.
