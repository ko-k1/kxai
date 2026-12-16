# I-099: a search reads the whole project

Status: draft — 2026-12-16 (proposed in [`dev/now.md`](../../dev/now.md); nothing agreed yet)

## Goal

A turn's `grep_code` searches every file the turn may read, and its result
says when it stopped and what it left unsearched. A question about a
project of more than 100 files is then answered from the files that hold
the answer, and P11 passes on LM Studio and Kilo as it does on the
reference harnesses.

## Evidence

- **The cap.** `MAX_GREP_FILES = 100` in
  `crates/agents/src/repository_tools.rs`. `RepositoryGrepCode` reads the
  first 100 paths of the sorted listing that match `path_glob`, then answers
  `No matches found across 100 files.` or `<n> matches across <k> files`,
  with no word that it stopped. Every turn, explorer, and code worker builds
  its `grep_code` there (`code_repository_tools_recorded`, called from
  `crates/application/src/chat_tools/mod.rs`, `agent/repository_scope.rs`,
  and `workspace.rs`). This repository has 1,178 tracked files, so a search
  here reads under a tenth of it. `search_files` already names how many
  paths it left out; `grep_code` alone hides its cap.
- **P11 at the baseline** ([parity baseline](../../docs/quality/parity-baseline.md),
  2026-12-07; "where is a chat turn's repeated tool call stopped, and on
  which call?" over this repository). Run 1 passed in 432 s and 375k tokens,
  22 model calls, after 11 searches saw only `.agents/`; opencode took 148 s
  and 73k (5 calls), pi 114 s and 66k. Run 2 failed: a search narrowed to
  `crates/**/*.rs` never reached `crates/core/`, and the model, told "No
  matches" for names it had just read, answered from the worker's stall
  watch. Recorded on the [Code search in a turn](../../dev/gaps.md#daemon-kotelid)
  row.
- **P11 since.** The Skills, MCP, and Interruptions live batches (I-095,
  I-096, I-092) each read FAIL in one or two runs: the failed-rounds guard
  stopped a turn that repeated a `read_file`, and once (I-096 S4) two
  `grep_code` calls alternated 112 times each to the 250-call limit, 1,141 s
  and 9.34M tokens. I-098 S2 removed the failed-rounds stop, so such a turn
  now runs to its limit, each repeated call refused. P11 has not run since
  I-098.
- **The references.** opencode's and Kilo's `grep` search the whole tree
  with ripgrep (the baseline: 5 and 4 calls on P11). Claude Code's Grep is
  ripgrep with output modes, file names by default, and a `head_limit`.
  pi's `grep` (1.7.0, as installed) runs ripgrep with `.gitignore` respected,
  stops at 100 matches or a byte cap, and names the truncation in its
  result. Codex has no search tool and runs `rg` in its shell. None stops at
  a count of files.

## Scope

- In: S1, `RepositoryGrepCode` (`koteli-agents`) and its tests, a linked
  test on the fixture model, the `grep_code` row of the
  [tool contracts](../../docs/agents/conversational-agent.md#built-in-tool-contracts),
  the gaps row, and `CHANGELOG.md`; S2, live P11 runs recorded in the parity
  page; S3, the review.
- Out: a new dependency (ripgrep or the `grep` crates), asked first if S1's
  timing calls for one; new arguments (output modes, context lines, case
  flags) or a ranked order of results, unless S2 shows them the cause of
  koteli's extra calls; `search_files` and `read_file`, whose bounds their
  results already state; the repeated-call guard, which stays with the
  [Interaction routing](../../dev/gaps.md#semantic-world) row unless S2 shows
  the loop without the cap; the GUI.

## Changes (S1)

| File | Change and why |
|---|---|
| `crates/agents/src/repository_tools.rs` | `grep_code` reads every path the repository lists, through the same ignore policy, with no count of files. It stops at `max_results` matches (default 30, unchanged) or at a read budget set from S1's timing, and the result says which, with how many files it searched of how many and a hint to narrow `path_glob` or the pattern. It never answers "No matches" over files it did not read. Files over 1 MiB are counted as skipped, the first few named, so a large project cannot flood the result. |
| `apps/cli/tests/end_to_end/` (a new file beside `in_place.rs`, on `fixture_model.rs`) | A turn's `grep_code` on a project of more than 100 files finds a match in the last file of the sorted listing. |
| `docs/agents/conversational-agent.md` | The `grep_code` row: the whole project, its bounds, and what its result says when it stops. |
| `dev/gaps.md` | The "Code search in a turn" row: what is built, and Done once S2 shows P11. |
| `CHANGELOG.md` | An `[Unreleased]` entry. |

## Behavior and compatibility

The tool's result text changes; the model reads it, no client parses it.
No wire, persisted, config, or CLI change. A search over a large project
reads more files and takes longer: S1 times it on this repository and on a
fixture of 20,000 files and sets the read budget from that.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A match only in the last of 1,200 files is found | unit, linked | found / not found with the 100-file cap restored |
| A search stopped at `max_results` or the read budget says so, with files searched and files left | unit | the stop named / a result with no stop line |
| No match reads `No matches in <m> files`, `m` every file it may read | unit | `m` counted / `m` capped at 100 |
| A path the agent policy hides, `.git/`, and generated trees are never read | unit, through the ignore-policy repository | not read / read with the policy removed |
| Many oversized files are counted, not each listed | unit | bounded / one line per file |
| A turn stopped mid-search ends the search | unit or linked | ends / runs on |

Each check is seen failing once against a build without the change.

## Verification

- S1: `cargo test -p koteli-agents`, the linked test, the timings,
  `python .agents/skills/verify-change/scripts/gate.py`, and one P11 run on
  LM Studio as a smoke check.
- S2: `scripts/parity/run.py --harness koteli` and `--harness koteli-kilo`,
  P11 three times on LM Studio `qwen4-35b-a3b` (65,536) and on Kilo nemotron;
  P1–P10 once on LM Studio against the baseline; the greenfield prompt by its
  rubric. Recorded in the parity page: outcome, calls, tokens, time, and
  whether any search stopped at a bound. No re-attach check: the change is a
  tool, not the turn path.
- S3: [review-change](../skills/review-change/SKILL.md) over S1's and S2's
  diff.

## Risks and rollback

- A search over a large tree is slower and reads more: the read budget
  bounds it, and its result says so.
- The first 30 matches in sorted order may all sit in docs: the result says
  it stopped and how to narrow, as pi's and opencode's do. A ranked order
  waits on S2's evidence.
- Rollback: revert S1's commit; nothing persisted changes.

## Approvals needed

None on the ask-first list. A new dependency, if S1's timing calls for one,
is asked first.

## Progress log

- 2026-12-16 — Proposed as I-099 in `dev/now.md` by select-work: Initiative
  None; the one Design row (the session task list) deferred by the user; no
  row Not Yet Documented; this Partial row taken under override 2 (with 1).
  Next: the user approves, changes, or drops it.
