# I-103: koteli's time and tokens meet pi's

Status: complete — 2026-12-25 (S1–S22 done, T-447 to T-475, but for S18b, built and left out; I-103 closed)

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
| Rerun | koteli and pi on P1–P30 on LM Studio, three runs each (changed from one by the user, 2026-12-21, after S3 showed one scenario ranging 178–493 s on one build), against the comparison of 2026-12-20; P12 judged by the rubric. |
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

## S1: where the tokens go

Measured on 2026-12-20 (T-447) from the kept runs of the comparison of
2026-12-20, plus one P1 run of each harness through a proxy that saved
every request body (`~/.cache/koteli-runs/2026-12-20-i103-s1-capture/`).
koteli's counts come from `kotelid.log` (`chat model turn done … input_tokens
output_tokens reasoning_tokens`) and its session files; pi's come from its
session JSONL (`usage` on each assistant message). Agents' own calls (P28,
P29) are left out.

### Totals over P1–P30

| | Calls | Input | Output | Reasoning |
|---|---|---|---|---|
| koteli | 276 | 2,006k | 51k | 20k |
| pi | 244 | 939k | 57k | 11k |

The gap is input, 1,068k tokens. Output is about the same. koteli made
more calls than pi on 15 scenarios and fewer on 10.

### The first request

P1, as each harness sent it:

| | System prompt | Tool definitions | Tools | First call's input |
|---|---|---|---|---|
| koteli | 1,065 chars | 9,418 chars | 11 | 2,676 tokens |
| pi | 2,404 chars | 2,956 chars | 4 | 1,439 tokens |

koteli's tool definitions by size: `agent` 2,352 chars, `web_fetch` 1,248,
`bash` 950, `run_checks` 851, `remember` 843, `edit_file` 674,
`grep_code` 669, `read_file` 609, `web_search` 504, `write_file` 395,
`search_files` 301. pi's: `edit` 1,219, `read` 711, `bash` 565, `write`
453. pi sends `max_completion_tokens: 8192`, and koteli sends no limit; no
other request parameter differs. The fixed difference, 1,237 tokens a call,
comes to 341k over koteli's 276 calls: 32% of the gap.

### Where the rest goes

| Scenario | koteli | pi | What differs |
|---|---|---|---|
| P27 A broad question | 26 calls, 542k input | 12 calls, 82k | koteli ran `grep_code` 9 times with one pattern each (67–6,899 chars a result), read two files whole (8,001 and 14,238 chars), then ran 14 `bash` calls. pi chained searches in one `bash` call (`rg -l … \| head; ls …`) and read with `offset` and `limit` (4,359 chars). Every result stays in the history, so each later call carries it: koteli's calls averaged 20,800 input tokens. About 428k beyond the fixed difference |
| P12 Greenfield | 20 calls, 346k input; 1,395 s of model time | 13 calls, 94k | One planning call took 578 s with 6,994 reasoning tokens, 41% of koteli's P12 time; pi's longest call took 164 s. The baseline's two koteli P12 runs had the same shape: one call of 941 s (9,106 reasoning tokens), and one of 1,733 s. About 227k input beyond the fixed difference, from 7 more calls and `run_checks` results (8,592 chars over 4 calls). koteli's result passed the rubric, with tests; pi's did not |
| P11 A large codebase | 6 calls, 60k | 7 calls, 42k | 3 `read_file` results of 21,317 chars together, against pi's 2 `read` results of 12,041 |
| P13 Many asks | 11 calls, 62k | 9 calls, 35k | The fixed difference and 2 more calls |
| P1, P6 | 4 and 5 calls; 12k and 21k | 3 and 4 calls; 5k and 9k | The fixed difference and one more call each. P1's reads were the same size; koteli read a different file |

Time: the gap is 1,668 s. P12 makes 731 s of it, P28 310 s (one change
agent at a time, the user's decision in ADR-0024), and P27 188 s.
Whether LM Studio's prompt cache hides most of the fixed difference after
a turn's first call is UNVERIFIED.

### Fixes, each set against the references

| # | Fix | pi | opencode, Claude Code | Expected | Ask first |
|---|---|---|---|---|---|
| A | Make the default turn's tool definitions about pi's size: shorten each description, and leave off the turn the tools pi covers with `bash` (`run_checks`, `search_files`), or the ones a turn rarely uses (`web_search`, `web_fetch`, `remember`), offering them when the conversation asks | 4 tools, 2,956 chars | Both offer more (their first requests were 6,525 and 13,268 tokens on P1), and both were slower than koteli in the comparison | Up to 341k tokens (32%) at pi's size | Yes: a tool removed from the default turn |
| B | Tell the model to batch its searches: independent searches in one reply, or one `bash` with `rg` chained, and to read large files with `offset` and `limit`. koteli already runs consecutive reads and searches together, up to 8 | Its prompt: "Use bash for file operations like ls, rg, find" | Claude Code's prompt asks for independent calls in one reply | Most of P27's 428k and P11's gap; measured on P27 and P11 before and after | No |
| C | Give `grep_code` a files-only mode, the default when no `max_results` is asked: paths with match counts, not lines | `rg -l` through `bash` | Claude Code's Grep defaults to files with matches | Part of P27's results (31,490 chars over 10 calls); the gaps row's "output modes", deferred until a run asks for them | Yes: the tool's arguments change shape |
| D | Find why koteli's P12 planning call reasons for 7,000–9,000 tokens: replay that call against LM Studio with one change at a time (pi's system prompt, pi's tool set, an output limit of 8,192 like pi's), three times each, before choosing a fix | Sends `max_completion_tokens: 8192` | Not measured | Up to about 500 s of P12's 731 s, if the cause is koteli's request | No: a measurement |
| E | One change agent at a time on a local model (P28's 310 s) | No agents | Both run agents at once | Kept: the user's decision in ADR-0024 Decision 5 | The user |

### The user's picks

2026-12-20, the user picked all four fixes the question offered: "A:
smaller tool set, B: batch searches, C: grep_code files-only, D: find the
P12 reasoning". The question named A's tools leaving the default turn and
C's change to `grep_code`'s arguments as ask-first items, so both are
approved with the pick. E stays as the user decided in ADR-0024. Slices:
S2 builds A, S3 builds C, S4 builds B (after the tool set settles), S5
measures D and fixes it if the cause is koteli's request. Then S6 reruns,
and S7 reviews.

## S15: what is left, and the third round's fixes

Measured on 2026-12-24 (T-467) from the kept runs, none made again. koteli:
every run since S12 (S12's three a scenario, and S12b–S14's on P11, P14,
P23, and P27, without the cases put up on purpose). pi: S6's three and the
comparison's one. Medians per scenario, summed over P1–P30. Scripts:
`~/.cache/koteli-runs/2026-12-24-i103-s15-analysis/`.

| | koteli | pi | More |
|---|---|---|---|
| Model calls | 296 | 272 | 24 |
| Tokens sent | 1,530k | 1,164k | 367k |
| Tokens written, reasoning included | 71.5k | 60.3k | 11.2k |
| Model time at S6's speed | 5,794 s | 4,908 s | 886 s |

**pi's tokens were recorded too low.** The runner adds up what a turn
prints, so it misses the agents pi's model starts itself with
`pi --print`: in all three of S6's P28 runs and one of its P29 runs. With
them pi's S6 total is 1,248k, not 1,161k, and S12's koteli was 32% over it,
not 42%. koteli's agents were always counted. Times and verdicts stand.

### Where the tokens go now

- The fixed part of each request: 1,983 tokens to pi's 1,439 on P1, so
  about 140k over the calls outside P28 and P29. `agent`'s definition is
  2,258 of the 6,391 characters of definitions. In the 142 runs made since
  S9 outside P28 and P29, no turn called it.
- P11, 199.6k to pi's 60.4k: after a `read_file` cut at 200 lines the model
  asks for the same lines again. 7 of the 9 runs since S12b did, in 31
  calls that sent 573k of the 1,802k tokens (32%). The repeats come with no
  reasoning before them; S10's hint and S12d's refusal stop the loop, but
  only after it has cost.
- Replies that only edit: 53 to pi's 40, each sending the history again.

### Where the time goes now

By characters written (P28 and P29 left out, whose agents' text is not
kept), at 3.6 characters a token and S6's speed:

| | koteli | pi | More | In time |
|---|---|---|---|---|
| Reasoning | 56,820 | 38,012 | 18,808 | 388 s |
| Edits | 53,886 | 47,446 | 6,440 | 133 s |
| Answers, and text between calls | 35,834 | 29,363 | 6,471 | 134 s |
| Whole files | 23,379 | 20,492 | 2,887 | 60 s |
| Commands and the rest | 17,718 | 16,668 | 1,050 | 22 s |

- Reasoning: all of it is in P12, P18, and P23. In the other 25 scenarios
  koteli reasons 3% less than pi.
- Edits: koteli's quote twice the unchanged lines inside the text they
  replace (18,198 characters to 8,382 over 90 runs), each written twice, in
  the old text and in the new. `edit_file` takes one replacement a call and
  says nothing about length; pi's `edit` takes several, and asks for short
  matches without "large unchanged regions".
- Answers are longer than pi's in 23 of 30 scenarios.

### Ideas the kept runs did not bear out

- That the model does not see its earlier thoughts: a request grows by them
  (P18: 2,332 tokens more after 2,153 of reasoning).
- `read_file` showing 2,000 lines, as pi does: worked out over the kept
  runs, calls fall (P11: 12 to 8, 16 to 10) but tokens do not (P11: 139k to
  138k, 200k to 173k, 145k to 215k; P27: 92k to 140k), since the whole file
  goes with every later call.
- The envelope around tool results: 271 tokens for 1,000 characters to
  pi's 255, and no more a step.
- S11b's sentence put back: P18 reasons 3.5k characters with it and 16.8k
  without (7 and 6 runs, one-sided p = 0.004), but P12 takes 853 s with it and 676 s
  without (6 runs each, at S6's speed). No net gain.
- A command's result cut at 4,000 characters: 10 of S12's 345, eight of
  them read again. Too little to pick alone.

### Fixes, each set against the references

| # | Fix | The references | Expected | Ask first |
|---|---|---|---|---|
| I | `agent` is loaded on demand, as S2's five tools are, and the prompt's rules about agents shrink to one sentence | pi has no agents; Claude Code, opencode, and Codex offer theirs on every turn | About 600 tokens a call: 155k, and a first request smaller than pi's. P28 and P29 pay one call more | Yes: a tool off the default turn |
| J | Edits that write less. Three forms measured on the model before one is built: today's, pi's (several short replacements a call), and an edit by line number, which quotes no old text | pi: several a call. Codex: a patch with several hunks. Claude Code and opencode: one a call. By line number: none of them | pi's form up to 155 s and 58k tokens. By line number up to 500 s, unproven, and reads would have to show line numbers | Yes: the tool's arguments |
| K | The prompt asks for concise answers | All four do: "Be concise in your responses" (pi), "short and concise" (Claude Code), "concise, direct, and to the point" (opencode), "very concise" (Codex) | Up to 134 s. S4's sentences cost P27 four of six runs, so P11 and P27 are run first | No |
| L | A `read_file` asked for again, when it was cut and the file has not changed, returns the lines that follow | None: they show 2,000 lines at once, which the kept runs do not favour here | P11: 30k to 64k tokens and a few calls | No |

Together about 1,340k tokens to pi's 1,248k, and about 5,470 s to pi's
4,908 s: nearer, and short of the bar unless the edit by line number holds
or P18 falls back to where it was before S11b. P12, P18, and P23 make 551 s
of the 886 s and vary by more than their gaps, so three runs cannot judge
them: the rerun takes ten of each, on both harnesses. The runner counts
pi's own agents before it.

### The third round's picks

2026-12-24, the user picked all four: "Smaller requests, Cheaper edits,
Short answers, Reads that continue" (I, J, K, L). The question named
`agent` leaving the default turn and the change to `edit_file`, so both
ask-first items are approved with the pick. Slices: S16 counts pi's own
agents, S17 builds I, S18 builds L, S19 measures and builds J, S20 builds
K. Then S21 reruns, and S22 reviews. S16–S18 can be built without the model
server; S19 and S20 begin with measurements on it.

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
- 2026-12-20: S1 measured (T-447): the gap is input tokens, 1,068k; the fixed difference per call is 32% of it, P27's exploration about 40%, P12 about 21%. Fixes A–E set against the references, waiting on the user's picks.
- 2026-12-20: S1 done (T-447). The user picked A, B, C, and D; S2–S7 set in `now.md`.
- 2026-12-21: S2 done (T-448), fix A as "Load on demand": a daemon turn holds back `search_files`, `web_search`, `web_fetch`, `run_checks`, and `remember`, named in `load_tools`. P1's first request fell from 2,676 to 1,940 prompt tokens (definitions 9,396 → 6,430 chars), against pi's 1,439: the fixed difference per call is 501 tokens, from 1,237. Not "about pi's size": `agent` (2,352 chars) stays in full by the design picked. P1, P9, P15, P16, P19, and P30 pass on LM Studio, `load_tools` called before `run_checks` (P9) and `remember` (P15, P16). Their totals are flat against the comparison (167.6k against 167.4k tokens, 698 s against 611 s): one run each, where P1 delegated to an explorer and P16 re-read files. S6 judges.
- 2026-12-21: S3 done (T-449), fix C: `grep_code` lists matching files with counts unless `output: "lines"` asks. Its output shrank: P27's grep results were 31,490 chars over 10 calls in the comparison, now 538–1,564 chars a run; P11's 7,482, now 1,082–9,025. The totals did not follow, over three runs each on LM Studio: P27 178 s/102k, 493 s/404k, 353 s/280k (earlier runs 317–393 s, 202k–544k); P11 461 s/250k, 190 s/133k FAIL (it answered about the workers' stall watch, not the chat loop's repeat guard), 391 s/191k (I-100's three: 114–224 s, 109k–333k, all PASS). What decides them is the path: `bash` (one P27 run, 18 calls, 26,780 chars) and explorers. Explorers ran in 4 of 12 runs since S2, against 0 of 30 in the comparison; a replay of the first request (five each: before S2, after, after with `search_files`) did not show S2 making the first reply delegate (P11's prompt: 2, 0, and 1 of 5). Open for S6 and S7.
- 2026-12-21: S6 set to three runs each for koteli and pi; the user: "yes, three runs each".
- 2026-12-21: S4 tried and dropped (T-450). Fix B as a sentence in the auto and explorer prompts (searches and reads that do not depend on each other in one reply, `rg` chained in one `bash` call, `offset` and `limit`). Batched replies rose from 2 of 69 (S3's runs) to 17 of 145. P11 passed 6 of 6 (159–419 s, 113k–314k); P27 passed 2 of 6, with 1 PARTIAL and 3 FAIL, against S3's 3 of 3, each failure a confident answer naming only the planned tools; a second wording ("read as much as the question needs") failed P27 twice of three. The user, asked: "Drop it". Both prompts are as before S4.
- 2026-12-21: S5 done (T-451), no fix: the cause is not koteli's request. P12's turn-2 call (6,994 reasoning tokens in 578 s, about 13 tokens a second as the turns around it) was rebuilt from the session (3,203 prompt tokens, as the log) and replayed on LM Studio. Reasoning tokens, median of each: as sent 1,945 (6 runs, 634–4,679); pi's system prompt 2,008 (3 runs, one at 6,844); pi's 4 tools 864 (6 runs, 273–1,705); koteli's tool set since S2 814 (5 runs, one at 4,482); tool results raw 2,316 (3 runs); `max_completion_tokens: 8192` 558 (3 runs, the limit never reached). A call reasoning past 4,000 tokens came with pi's prompt as with koteli's: it is the model's sampling. Fewer tools lowered the typical call, as S2 did. Files: `~/.cache/koteli-runs/2026-12-21-i103-s5-replay/`.
- 2026-12-22: S6 done (T-452): the bar is not met. koteli and pi on P1–P30, three runs each, at `6ff7e4e0` ([parity baseline](../../docs/quality/parity-baseline.md#i-103-rerun-2026-12-22)). By the medians koteli took 7,726 s and 2,720k tokens against pi's 4,992 s and 1,161k (the comparison: 6,538 s and 2,140k against 4,870 s and 994k), faster on 6 of 30 and with fewer tokens on 6. koteli's three run totals span 6,880–8,513 s and 2,149k–3,230k. P12 makes 1,670 s and 854k of the gap: 27–40 model calls, and the model wrote scripts without tests in all six runs, so P12 is PARTIAL for both (koteli's was PASS in the comparison). Without P12: 5,463 s and 1,765k against 4,400 s and 1,060k. Every other koteli verdict is as in the comparison.
- 2026-12-22: S7 done (T-453): review-change over `d19f775b..74f03954` (S2's and S3's code, 12 files, and the records). One finding, decided by the user: fix C's approved words were files "the default when no `max_results` is asked", while S3 built files unless `output: "lines"` asks, so a call setting `max_results` alone gets files; in S6 that was 1 of the root turns' 64 `grep_code` calls (P27, run 3). The user, asked on 2026-12-22: "Keep as built", so `output` is the one switch, as Claude Code's Grep has it; no code change. Checked clean: `DeferredTool` delegates every `Tool` method (`requires_confirmation`, `stopped_result`, the streaming `invoke` included); only the daemon turn builds a turn's tools outside tests, so its deferral and `tool_definitions` (the TUI's context estimate) agree; MCP tools are named `mcp__<server>__<tool>` and cannot be taken for a held-back tool; no prompt names a held-back tool; a `[[command_tool]]` named `load_tools` is now refused, as `CHANGELOG.md` says; `grep_code`'s files output stops at `max_results` files and says so, and `tool_summary` reads the headline's count. No finding predates the diff. The bar is not met (S6); the Initiative waits on the user's verdict.
- 2026-12-22: second round approved (the user: "approve a new round of fixes for P12 and P27"). From S6's sessions: on this model a call's time is its generated tokens, about 74 s per 1,000 (reply and reasoning), against 0.08 s per 1,000 input tokens and 1.2 s a call, the same for pi, so the prompt cache holds and time follows what the model writes. Over 90 runs each koteli generated 282k tokens (196k reply, 85k reasoning; koteli logs reasoning apart from output) to pi's 188k (40k reasoning); P12 is 21.2k of the difference per run, P27 2.5k, P23 2.0k, P11 1.7k. P12's planning call (its second) reasoned 2,993–13,318 tokens in koteli's three runs and 275–530 in pi's; pi sends `max_completion_tokens: 8192` on every request, koteli no limit (`Conversation::max_tokens` 0), and S5's three limited replays reasoned 456–1,072 against 634–4,679 unlimited. P27: in two runs of three the root asked an explorer (about 300 s, 15–19 calls), then made 13–15 calls of its own over the same code (603 and 614 s); the run without one took 399 s. Tool results were about pi's size (35–63k chars to 34–48k). P12: 27–40 calls with 18–26 `bash` checks, against pi's 12–15 and 6–9. Picks: "F: output limit, G: narrower explorer, H: fewer P12 checks", as S8–S10, then a koteli rerun (S11) and the review (S12).
- 2026-12-22: S8 done (T-454). Fix F built (`03dd4387`): an OpenAI-compatible request whose caller sets no limit asks for at most 8,192 tokens (`max_tokens`; `max_completion_tokens` on the `openai` provider, whose reasoning models refuse the other, while a strict server such as Mistral's refuses an unknown field), and an answer cut there is asked for again once without it, a `reset_partial` retry status sent and both calls' tokens counted; a limit the caller set still fails when reached. Measured first (`~/.cache/koteli-runs/2026-12-22-i103-s8-replay/`): P12's planning call, streamed, ten rounds of four variants interleaved: no limit and `store: false` (also no limit) reasoned past 2,000 tokens in 8 of 20 calls (up to 10,770; mean 2,383, 251 s a call), `max_completion_tokens` and `max_tokens` of 8,192 in none of 20 (at most 1,922; mean 999, 95 s); one-sided Fisher p = 0.0016; no limited call was cut. Tests seen failing first: the default limit in the request (and its `openai` field), a cut stream asked again with the reset and summed usage, a cut answer not streamed; the guard that a caller's own limit still fails, seen failing against a build that retried it. Gate passed (12 steps, two build jobs after a low-memory stop at four). Live on LM Studio from a clean worktree at `03dd4387`, three runs each (`~/.cache/koteli-runs/2026-12-22-i103-s8-lmstudio/`): P12 677 s · 178k, 734 s · 124k, 955 s · 142k, against S6's 2,263 s · 955k, 1,720 s · 533k, 2,984 s · 1,258k and pi's 565–596 s · 85k–127k; its reasoning 1,112–2,690 tokens a run (S6: 6,895–19,803), its model calls 12–20 (S6: 27–40), no answer reached the limit, so the retry ran only in tests (UNVERIFIED live). P12 by the rubric: PARTIAL in all three, as in S6 (bash tools in `bin/`, a `qol` bash script with ten subcommands, a `qol.py` with ten; each worked on the fixture tree, a listening port, and a history file under a scratch home; no tests). P1: PASS · 46 s · 10k, 35 s · 10k, 29 s · 7k (S6's median 39 s · 10k). Kilo not run (UNVERIFIED there).
- 2026-12-23: S9 done (T-455). Fix G built (`142b603b`): the auto prompt and the `agent` tool's `explore` description tell the turn to read the project itself, even several files, and to hand the reading to an explorer only when it needs more read than fits in its context (ADR-0024's case), not for any question that needs many files read. Test seen failing first (`reading_goes_to_an_explorer_only_when_it_would_not_fit`, both texts). Gate passed (12 steps, two build jobs). Live on LM Studio, three runs each, before at S8's `03dd4387` and after at `142b603b` (`~/.cache/koteli-runs/2026-12-22-i103-s9-{before,after}/`): explorers went from 3 of 6 runs to 0 of 6; P11 PASS ×3 both, 212–391 s · 183k–295k before (median 388 s · 262k), 139–213 s · 108k–284k after (median 192 s · 201k); P27 PASS, FAIL, FAIL at 287–413 s · 234k–272k before (median 388 s · 253k), PASS, FAIL, PASS at 254–326 s · 180k–314k after (median 295 s · 266k). G lowered no outcome. Found on the way: since S8's output limit P27 passed 3 of 6, against 3 of 3 in S6. Two of its three FAILs, and P12's second S8 run, ended on the repeat guard after the model asked for the same whole file again instead of reading on, though the cut read ended "(use offset=201 to read more)": back-to-back identical `read_file` calls in 5 of 18 sessions since S8, against 2 of 99 in S6. The user, asked on 2026-12-22: "Guard names the offset", as the next Slice before H. Queue: S10 the guard names the offset, S11 fix H (measurement), S12 the koteli rerun, S13 the review.
- 2026-12-23: S10 done (T-456). Built (`88763571`): `Tool::repeat_hint(args) -> Option<String>`, `None` by default; the loop's repeat refusal ends with the tool's hint; `read_file` (the repository tool of turns, explorers, and workers) reads that window again, path policy first and unrecorded, and says `Its result stopped before line N: to read on, call read_file with offset N.` when it stopped before the end of the file; `DeferredTool` and `ConfirmEachCall` pass it on; `text_window::next_offset` reads the footer it writes. Tests seen failing first, each on its assertion (the loop's refusal, the footer parser, `read_file`'s hint, the held-back tool's). Gate passed (12 steps). Live on LM Studio, P27 six times from a clean worktree at `88763571` (`~/.cache/koteli-runs/2026-12-23-i103-s10-lmstudio/`): PASS 317 s · 257k, FAIL 202 s · 135k, PASS 357 s · 349k, PASS 181 s · 132k, PASS 180 s · 91k, PASS 275 s · 268k (5 of 6; S8–S9's builds 3 of 6, S6 3 of 3, pi's S6 median 239 s · 153k). No session repeated a `read_file` back to back and no call was refused as a repeat, so the hint never reached the model live (UNVERIFIED there); the rise from 3 of 6 is not shown to be the hint's. The FAIL left out the code-graph and image tools, a search miss also seen in S9's before run 3.
- 2026-12-23: S11 done (T-457). Measured on LM Studio from clean worktrees, both with the runner at S10's `88763571` (`~/.cache/koteli-runs/2026-12-23-i103-s11-{with,without}/`); "without" is that build with the auto prompt's "To check, build, or test the project, call run_checks or run the command, and answer with what it found." taken out (scratch worktree `i103-s11-without`, uncommitted). With the sentence: 1,211 s · 374k, 1,634 s · 595k, 780 s · 118k (median 1,211 s · 374k); 28, 32, 13 model calls, 20, 24, 7 of them `bash`. Without it: 596 s · 78k, 3,600 s (the limit) · 446k, 662 s · 145k (median 662 s · 145k); 10, 20, 15 calls, 3, 4, 8 `bash`. pi's S6: 565–596 s, 85k–127k; S8's three runs with the sentence: 677–955 s, 3–14 `bash`. By the rubric: with ppp (no tests in any run; every tool builds and runs); without p, F (the limit), p. Run without-1 is the first P12 run since S6 to write tests: `tests/run.sh` passes 11 of 11 under a scratch HOME, but `big` prints a 3 MB file as "0.0 MB", `dupes` lists files with no duplicate, and the `--init` wrapper passes `mkcd` twice so `qol mkcd DIR` never enters DIR; `serve`, `port`, `killp` (on a test server it started), `slow`, `topcpu`, `empty`, `upd`, `extract`, `json`, `hash`, `count`, `urlenc`, `urldec`, `rmtrash` do what the help says; `clip`, `pastebin`, `weather` not run (the user's clipboard, outside sites). Run without-2 spent its hour on size, not checks: its third model call reached the 8,192-token default limit after 10 min and was asked again (S8's cut-retry path, seen live for the first time: the turn went on; that call took 885 s in all), then 17 calls wrote 21 files at about 2,500 output tokens and 190 s each, with 4 `bash` calls. So without the sentence `bash` calls fell from 7–24 to 3–8 and two of three runs came within pi's range, but three runs a side and S8's faster runs with it leave the time and token gain unproven. Brought back to the user.
- 2026-12-23: the user chose "Drop it (Recommended)" for the checks sentence; S11b (T-458) added before S12.
- 2026-12-23: S11b done (T-458). Built (`7b32f105`): the auto prompt no longer has the sentence; a WHY on `AUTO_PROMPT` cites S11. `the_auto_prompt_does_not_push_a_turn_to_check` was seen failing first (it panicked on the sentence), then passed with chat's other 24 tests. Gate passed (12 steps). Its live evidence is S12's rerun, P5's test fix running its checks included (UNVERIFIED until then).
- 2026-12-23: S12 done (T-459): the bar is not met, though it is nearer. koteli on P1–P30, three runs each, at `50781d24` ([parity baseline](../../docs/quality/parity-baseline.md#i-103-rerun-2026-12-23); `~/.cache/koteli-runs/2026-12-23-i103-s12-{lmstudio,lmstudio-p20,lmstudio-rest}/`, joined in `…-combined/`), against S6's koteli and pi. By the medians 6,510 s and 1,645k tokens, 5,852 s at S6's server speed, against S6's 7,726 s and 2,720k and pi's 4,992 s and 1,161k; without P12 5,156 s, also at S6's speed, and 1,513k against 4,400 s and 1,060k; faster than pi on 6 of 30, fewer tokens on 6. 84 PASS and 6 PARTIAL, as in S6: P25 one run better, P23 one worse. S11b's evidence: outside P12 a build or test ran after the last code edit in 57 of the 57 runs that changed code (S6: 57 of 57), P5's `cargo test` before and after its fix in three of three. S10's hint seen live twice (P11), a read from another line following each time. What is left: the time is what the model writes (813 s of 874 s of model time), most of it in P18, P23, and P12; of the 484k tokens P11 is 184k, where `grep_code`'s files-only answers (S3) are searched again. P18 took 423 s at S6's speed to S6's 111 s. Run again on this build with S11b's sentence put back and without it, three each (`~/.cache/koteli-runs/2026-12-23-i103-s12-p18/`; the sentence restored in the scratch worktree `i103-s12-with-src`, uncommitted), its medians were 235 s and 395 s: too few runs to lay it on S11b, whose net gain over P12 and P18 is not shown. P23's third run found a hole: a file changed between two turns of a conversation is overwritten unnoticed when the next turn rewrites it without reading it again. P12's tools were judged again for four batches at one depth (`~/.cache/koteli-runs/2026-12-23-i103-s12-p12-judge/`). Candidates for the user, none built: `grep_code` shows the lines when few match (S7 kept `output` as the one switch, before this evidence); the stale-write check reaches back to what the conversation read; S11b's sentence back or not; `edit_file` takes several replacements in one call. For S13: in `crates/application/src/daemon/chat.rs` S11b's test was put between S9's test and its doc comment, so that comment now heads the wrong test.
- 2026-12-23: the user, asked whether to add two of S12's candidates ahead of the review: "yes, add both fixes before the review". S12b (T-460): `grep_code` shows the lines when few match, revising S7's "Keep as built" for such searches. S12c (T-461): the stale-write check reaches back to what the conversation read, its plan brought to the user before any code. S13 reviews both with S8–S11b.
- 2026-12-23: S12b done (T-460), built at `c43a8d89`: a search that ends with at most 20 matching lines shows them. Live: P11 PASS 6 of 6 and P27 3 of 3, no outcome lower; repeated searches are gone, P27 costs less (93k at the median to 210k), P11 does not (201k to 154k over nine runs of S12's build, six of them run for this comparison). S12's 248k for P11, on which the fix was picked, was three dear runs. Candidates found, for the user: the repeat guard misses two calls that take turns (one P11 run in nine went to 250 calls and 8.75M tokens), and a cut read asked again gets the same lines (about a third of P11's tokens since S12b).
- 2026-12-23: S12c's plan (T-461) is with the user: it stores the version of each file a conversation last read or wrote in its session record. Planning found the hole wider than S12 recorded: a turn that writes in place, the default, has no such check at all.
- 2026-12-23: the user, asked for the stored field and the build: "yes, add the field and build the overwrite fix".
- 2026-12-24: S12c done (T-461), built at `2e9c5bb8`: a conversation remembers the version of each file it last read or wrote, in the turn, in later ones, after a restart, and in a fork, and `write_file` refuses to replace a file that holds another. Against the references: Claude Code refuses the same way, pi does not check. Live, P23's case made on purpose, three runs a build: S12b's build lost the other program's change in 3 of 3, this one in none, the write refused once in each run, then the file read and written again. P23 PASS 3 of 3 (S12: 2 of 3), no write refused in it. Found, for the user: a file the conversation saw only through a command (`cat`) is not covered; `~/.cache/koteli-runs/2026-12-23-i103-s12c/`.
- 2026-12-24: the user, asked whether to build either of S12b's and S12c's findings before the review: "yes, build both before the review". S12d (T-462): the repeat guard counts a call that keeps coming back while the turn learns nothing new. S12e (T-463): `write_file` refuses to replace a file never opened with `read_file`. S13 reviews both with S8–S12c.
- 2026-12-24: S12d done (T-462), built at `4f2d62f2`: a call is refused once it ran twice since the turn last had something new, and three replies of only such calls make the next one the last. No reference harness has such a check. Replayed over 926 kept turns of the six harnesses it changes one, the P11 loop. Live, that loop put back: S12c's build went round 30 more times in 3 of 3 (703k tokens each, stopped by the check), this one answered in 5 of 5 after 4 to 8 calls (63k–157k). P11 PASS 3 of 3, median 140k; `~/.cache/koteli-runs/2026-12-24-i103-s12d/` and `-p11/`.
- 2026-12-24: S13 done (T-464): the review of S8–S12e found two defects, both fixed. A server that counts S8's 8,192-token limit against the context window, or caps the model's output lower, refused the request and failed the turn; it is asked again without the limit. S10's hint could name a line past what the model had seen. Correction to the entries above that say pi sends `max_completion_tokens: 8192`: the parity runner's `models.json` sets that for it, and pi's own default is 16,384.
- 2026-12-24: S12e done (T-463), built at `e8c5f2ce`: over a file that exists and holds something, `write_file` writes only if the conversation has opened it. Claude Code refuses the same way; pi, Codex, and opencode do not check. Live, a file seen only through `cat` and changed by another program between two turns: S12d's build lost that change in 3 of 3, this one in none. It costs on ordinary work: in P14 (PASS 3 of 3, median 624 s · 147k; S12: 584 s · 92k) it refused 4 writes of files a command had just shown whole, for 18–114 s and 17k–35k tokens a run, and prevented nothing there; P23 PASS 3 of 3, none refused. Found, for the user: counting a file as opened when an earlier command showed its whole present text would let those through and keep the protection. Every Slice is done; the user's verdict is next.
- 2026-12-24: the user, asked whether `write_file` should also accept a file whose whole current text an earlier command already showed: "yes, build the write_file change". S14 (T-465).
- 2026-12-24: S14 done (T-465), built at `7d2b0c7e`: when a `bash` command ends, each project file it showed whole counts as read at that version. Not as offered to the user, a search of the earlier outputs when the file is written: that would miss another program taking a file's first or last lines away, since what is left was shown too (254 of 254 kept files over six lines). Claude Code counts files viewed with `cat` for its Edit; pi, Codex, and opencode do not check at all. Live, S12e's case made on purpose: another program's change kept in 3 of 3, and a file left alone replaced at once in 3 of 3. P14 PASS 3 of 3 with no write refused, median 596 s · 181k (S12e: 624 s · 147k, 4 refused); P23 PASS in 3 of 3, median 418 s · 132k, none refused. P14's tokens rose with the model's own repairs and P23's fell where S12e's rule had refused nothing, so three runs a build show no saving in the totals. `~/.cache/koteli-runs/2026-12-24-i103-s14/`. Every Slice is done; the user's verdict is next.
- 2026-12-24: third round (the user, asked whether to accept I-103 as it stands or start another round: "start another round on I-103"). S15 (T-467): the gap that is left, broken down from the kept runs. koteli sends 367k more tokens and takes 886 s more model time than pi, over all runs since S12. pi's token total was recorded too low, 1,161k for 1,248k. Four fixes, I–L, set against the references; the user picked all four: "Smaller requests, Cheaper edits, Short answers, Reads that continue". LM Studio's server was off that evening, so nothing was run on the model.
- 2026-12-24: S16 done (T-468), `6d6da5b6`: the parity runner adds up the sessions pi keeps, so the agents its model starts count. pi's S6 total is 1,248k tokens, not 1,161k; only P28 and one P29 run change.
- 2026-12-24: S17 done (T-469), `1f7a0a16`: `agent` is loaded on demand and the prompt's agent rules are one sentence. First request 1,400 tokens (S12: 1,983; pi: 1,439). On LM Studio P1, P28, and P29 pass, one run each, the last two loading the tool before they use it. (The model server, off when S15 was done, answered again that evening.)
- 2026-12-24: S18 done (T-470), `a6061e98`: fix L's cause was not the tool. The daemon sorted every tool's arguments by name, in the definitions and in the model's own calls sent back, so `path` came last and a call that meant to read on ended without its `offset`. pi sends them in order. Asked again on 20 kept turns, the model repeated the read in 15 with the sorted order and in none with the order kept. Live, P11 six times: PASS 6 of 6, median 120 s · 89k tokens, the dearest run 140 s · 104k; S12b–S12d's nine: 215 s · 195k, the dearest 304 s · 341k; pi's three: 119 s · 63k. No read came twice (31 did in the nine). `read_file` calls that give an `offset`: 77%, from 20%; `grep_code` calls that give a `path_glob`: 69%, from 16%, and an `output`: all, from 5%. The form the user picked, the following lines for a repeated read, was built first (T-471, `2d5d5898`): alone it cut the tokens of 12 replayed loops by a fifth, and P11 passed 6 of 6 at a median of 109 s · 88k with one loop left. With the order kept nothing asked for the same lines again, so it waits for the user's word. Tried on the way and dropped: an answer in words only, which made the loops longer; line numbers in `grep_code`'s files-only answers, which changed no read in 32 replies.
- 2026-12-25: S19 done (T-472), `f0a010c6`: one `edit_file` call makes several replacements, as pi's `edit` does. Eight editing replies of S12's runs asked for again in four forms, each followed to the end of its change, one sample each. Over the seven changes made in every form, today's form took 22 replies, 9,513 tokens written, 92,883 sent, and 890 s; the same with words that ask for several calls in one reply 17, 8,646, 70,325, and 762 s; a list with every rule and argument described 15, 8,100, 62,297, and 688 s; the list in the fewest words 14, 7,738, 60,464, and 647 s. No edit failed in any form, and six of the seven changes compiled at their end in each. The list in the fewest words is built: its definition is as long as the old one, and 61 tokens a request shorter than the longer list's. Edits by line number were measured too and dropped: they broke the file in 3 of 3 replies. P2, P3, and P7 three times each on this build (`~/.cache/koteli-runs/2026-12-24-i103-s21-c-edits/`): PASS in all nine. The model made 53 edits in 26 calls, where S12's nine runs made 53 in 53; one reply only went on with a file just edited, against 8; no edit failed, against 1. Medians at S6's speed, when pi's ran: P7 193 s · 46k tokens, from 226 s · 72k (pi 169 s · 41k); P3 102 s · 18k, from 110 s · 26k (pi 106 s · 18k); P2 51 s · 13k, from 57 s · 16k (pi 49 s · 14k).
- 2026-12-25: S20 done (T-473), `89ef9289`: the auto prompt ends with "Keep your final answer short, but leave out nothing that was asked for." The final answers of 36 of S12's runs asked for again with and without pi's words, one sample each: over the 32 given both ways the words took 9,059 tokens for 10,725 and 1,046 s for 1,168 s, and 11 of the 11 answers whose facts a scenario checks named them all, against 10 without. Whole turns judged otherwise. With pi's words, on the build with S19: P11 and P27 were complete in 10 of 14 runs, without them, on the builds since S18, in 16 of 17 (two-sided p = 0.15), and in the four rounds run in turn in 5 of 8 against 7 of 8. One P27 answer listed 15 of the 17 tools, two had not looked for the others, and one P11 answer gave the limit and not the call it stops, which its thoughts had named: the words cut the looking too. So a second wording was tried, its bar set before the runs: at most 1 of 16 incomplete on P11 and P27, and at least 5% less time and tokens. It passed all 16, and P1 and P9 three times each. Sums of the four scenarios' medians at S6's speed: 395 s and 247k tokens, against 447 s and 280k for every run without a sentence since S18 (25 runs) and 397 s and 231k with pi's words (22 runs). By scenario the difference in time is within chance (p 0.3 to 1). Runs: `~/.cache/koteli-runs/2026-12-25-i103-s20-with-1` to `-4`, `-without-1` to `-4`, and `-complete-easy`, `-complete-1` to `-8`; `2026-12-24-i103-s21-a`, `-s21-p27-order`, and `-order-p11`.
- 2026-12-25: S22 done (T-475), `14842477`: the review of S15–S21's code found one defect, fixed: the TUI's hunks below an edit that only adds or removes a line break had new line numbers one off (S19). Older than the round and left for the user, both in [gaps](../../dev/gaps.md): `ask` never ends when its control link alone goes silent, and `bash` refuses harmless commands that name a full path after `rm -rf`.
- 2026-12-25: S21 done (T-474). By the medians koteli is 2% under pi's time and 1% under its tokens with three runs each, 13% and 11% with ten of P12, P18, and P23; 82 PASS, 7 PARTIAL, 1 FAIL, lower than in the comparison on P12, and in one run of three on P19 and P24. Next: the user's verdict on the exit.
- 2026-12-25: the user's verdict: asked "Shall I close I-103 with this result, then fix these three bugs, each in its own pull request?", the user: "merged both, continue". The result is accepted and I-103 closed: time and tokens at pi's level; P12, and in one run of three P19 and P24, lower than in the comparison of 2026-12-20. S18b stays out: since S18 no read comes twice. The three bugs, older than the round, are tasks of their own, outside an Initiative.
