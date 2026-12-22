# I-102: one comparison batch for the user's verdict

Status: complete — 2026-12-20 (S1–S5 done, T-442 to T-446; I-102 closed)

## Goal

The user can judge whether koteli is comparable to opencode, Claude Code,
pi, and Codex, the step the
[release milestones](../../docs/operations/release.md#release-milestones)
put at about 3,000 commits, from one batch of every parity scenario
(P1–P30) run on all six harnesses at one koteli commit, on one model, and
one report that names each of koteli's losses with its cause.

## Evidence

- The reset phase is over: I-087 to I-100 closed by 2026-12-17, and I-101,
  the consistency and polish Initiative, closed on 2026-12-19
  ([`now.md`](../../dev/now.md) "Last closed"). `git rev-list --count
  origin/dev` read 2,961 on 2026-12-19.
- The [parity baseline](../../docs/quality/parity-baseline.md) holds one
  full comparison, P1–P12 of 2026-12-07 at `91f70951` (2,517 commits). Each
  later scenario was measured once, on the date its Initiative added it
  (P13–P30, 2026-12-08 to 2026-12-13). The live checks since I-098 ran
  koteli alone. No batch holds every scenario at one commit, and none
  shows the reset's later changes (I-098 to I-101) beside the reference
  harnesses.
- The harnesses installed on 2026-12-19: opencode 2.4.6, Claude Code
  2.1.353, Codex 0.174.0, pi 1.8.0, Kilo 7.8.18. Claude Code and opencode
  have both moved since the baseline (2.1.337 and 2.4.5), so their
  adapters are checked before the batch runs.
- Known open gaps on that path, from the dated sections: P11 on LM Studio
  still takes more time and tokens than opencode and pi (I-099, I-100), and
  P12 differed between runs on every harness.

## Method

The [runner](../../scripts/parity/run.py) and its adapters, unchanged in
method: each harness's default agent, non-interactive, in a scratch home,
on LM Studio `qwen4-35b-a3b` (the baseline's model and context), each run
judged by its hidden checks; P12 by the rubric, by hand. koteli also runs
on Kilo `nvidia/nemotron-3.5-super-vl:free`, the real path, as before.
Scenarios that no reference harness can drive from its command line (P24's
side question) are koteli-only, as their sections say.

A scenario's words and checks are not changed after its results are seen.
A runner defect found while running (an adapter broken by a version
change, for example) is fixed, with a test or a self-test seen failing
first, and the affected cells are run again.

A cell where koteli's verdict is below the best reference's, or where its
time is more than 1.5 times the reference median, gets a second run of
koteli and of the best reference. The baseline's limits say why: one run
is not a finding.

The LM Studio batch is long. The 2026-12-07 batch took 8 h 12 min for 12
scenarios, so 30 are estimated at about 20 h, and the second runs come on
top of that. It runs in the background, with `--out` on disk, and is
rerun by `--harness` and `--scenario` where the model server stops
answering.

## Scope

| Slice | Observable acceptance |
|---|---|
| S1, the runner at HEAD | `run.py --self-test` passes for P1–P30. A smoke batch of P1 on all six harnesses and on `koteli-kilo` gives each a verdict, and no run fails at setup. Every adapter fix has a self-test or an adapter test seen failing first. |
| S2, the LM Studio batch | `results.json` holds a verdict, time, and tokens, or a named reason, for every P1–P30 cell on six harnesses, at one koteli commit. P12 is judged by the rubric. The second runs from the method are made. |
| S3, the Kilo batch | `koteli-kilo` P1–P30, one run each, in its own `results.json`. |
| S4, the report | A dated "Comparison" section in the parity baseline: the tables, koteli's wins, each loss with its cause and the work that owns it, what was not measured (the TUI and GUI by hand, Windows), and the limits. `check_docs.py` and `check_markdown_links.py` pass. The same report is published as a page for the user's verdict, and its link is given. |
| S5, the review | review-change over the Initiative's diff, from before S1 to S4's merge. Each verified finding is fixed with a test seen failing first, or deferred by the user. |

## Non-goals

- Fixing koteli's losses in this Initiative. After the verdict, each one
  becomes its own Initiative, ranked by evidence. The exception is a
  runner defect.
- New scenarios, or a scenario's words or checks changed after its
  results are seen.
- The interactive clients (TUI, GUI) and Windows. The report names them as
  not measured, and the user compares them by hand.

## Approvals needed

- This Initiative, which covers the live model calls on LM Studio and the
  Kilo gateway in S1–S3.
- None of the ask-first list is expected: no dependency, no persisted or
  wire format, no deletion. Any change of that kind found while running
  is asked first.

## Feedback checkpoint

After S4, the user reads the report and gives a verdict. If koteli is
comparable, the pre-release steps follow
([readiness checklist](../../docs/operations/release.md#readiness-checklist)).
If it is not, the release is postponed again and koteli's losses become
the next reset Initiatives. The verdict is recorded in `now.md`, in the
user's words.

## Exit criteria

- S1–S5 done.
- Every P1–P30 cell holds a verdict or a named reason.
- The user's verdict is recorded.

## Progress log

- 2026-12-19: proposed. The user chose comparison prep over building the
  task list, settling release scope, or the P11 speed gap.
- 2026-12-19: approved by the user ("yes").
- 2026-12-19: S1 done (T-442): the self-test passed for P1–P30, and P1 passed on all six harnesses on LM Studio and on `koteli-kilo`, none failing at setup. No adapter needed a fix for the harness versions installed.
- 2026-12-20: S2 done (T-443). The LM Studio batch took 22 h 21 min at `33b5a8a9`. koteli: 29 PASS and 1 PARTIAL (P25, the model leaving out a line the skill gives, also seen on Claude Code and Kilo, and on pi in its second run). pi was faster on 25 of 30 scenarios; no other harness was faster on more than 2. P12 by hand: koteli PASS, pi and Kilo PARTIAL, the other three FAIL at the limit.
- 2026-12-20: S3 done (T-444). koteli on Kilo nemotron at `33b5a8a9`: 27 PASS, 2 PARTIAL (P12 by the rubric, with no tests; P16), and 1 FAIL (P25), with P28–P30 rerun after the gateway's free quota ran out mid-batch. P16 and P25 each passed their second run.
- 2026-12-20: S4 done (T-445). The report is the [comparison of 2026-12-20](../../docs/quality/parity-baseline.md#comparison-of-2026-12-20), also given to the user as a page. The checkpoint now waits on the user's verdict.
- 2026-12-20: the user's verdict: "comprare pi, still not enough". koteli is not comparable yet: against pi it is still not enough. The pre-release is postponed again, and the losses to pi become the next Initiative after S5.
- 2026-12-20: S5 done (T-446). The review fixed three claims the data did not hold: three quota refusals, not four; P12's FAILs at the hour are the harnesses' own; koteli's time is 51% of Kilo's. I-102 closed on its exit criteria.
