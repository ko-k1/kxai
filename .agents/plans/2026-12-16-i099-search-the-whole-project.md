# I-099: a search reads the whole project

Status: complete — 2026-12-17 (S1–S3 done, T-428 to T-431; I-099 closed)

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
| `crates/agents/src/repository_tools.rs` | `grep_code` reads every path the repository lists, in sorted order, through the same ignore policy, with no count of files (`MAX_GREP_FILES` goes). It stops at `max_results` matches (default 30, unchanged; at most 200, as `search_files`) or once it has read 64 MiB (this repository is 17 MiB), and the result says which, with how many files it searched of how many and a hint to narrow `path_glob` or the pattern. It never answers "No matches" over files it did not read. A file over 1 MiB or unreadable is counted as not searched, the first five named; a file with a NUL byte in its first 8 KiB is binary and counted, never matched, as ripgrep and git treat it. It yields to the runtime every 64 files, so a turn stopped mid-search drops it there (the working tree's reads never yield). The description says it searches the whole project. |
| `crates/agents/src/worker/tests.rs` | `worker_grep_code_reports_no_matches` asserts the new `No matches` text. |
| `crates/protocol/src/tool_summary.rs` | Found in S1: the TUI and `koteli-cli chat` fold a finished `grep_code` to its count of non-empty lines, so its first line counted as a match ("No matches" read "1 match"); only `<path>:<line>: <text>` lines count. |
| `apps/cli/tests/end_to_end/` (`fixture_model.rs`, a new `search.rs`, `main.rs`) | The fixture model's `GREP: <pattern>` makes a chat turn call `grep_code` and answer its result on one line after `COMMAND_PREFIX`; the new scenario asks it over a project of 1,200 files whose match only the last file of the sorted listing holds. |
| `docs/agents/conversational-agent.md` | The `grep_code` row: the whole project, its bounds, and what its result says when it stops. |
| `dev/gaps.md` | The "Code search in a turn" row: what is built, and Done once S2 shows P11. |
| `CHANGELOG.md` | An `[Unreleased]` entry. |

## Behavior and compatibility

The tool's result text changes; the model reads it, and the TUI and
`koteli-cli chat` count its match lines for a finished call's summary.
No wire, persisted, config, or CLI change. A search over a large project
reads more files and takes longer: S1 times it on this repository and on a
fixture of 20,000 files. The project's `.gitignore` is not read: the agent
policy (its defaults skip `target/`, `node_modules/`, `.claude/`,
`__pycache__/`, `.direnv/`, and secrets) decides what is searched, where
ripgrep also skips what git ignores. Reading `.gitignore` in `koteli-agents`
needs the `ignore` crate there or a change to the access policy, both
ask-first, so it is raised at S1's checkpoint. On the old pipeline
(`run_coding_task = true`) a worker's overlay records each file it reads, so
a worker's search now records every file it searched.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A match only in the last of 1,200 files is found | unit, linked | found / not found with the 100-file cap restored |
| A search stopped at `max_results` or the read budget says so, with files searched and files left | unit | the stop named / a result with no stop line |
| No match reads `No matches in <m> files`, `m` every file it may read | unit | `m` counted / `m` capped at 100 |
| A path the agent policy hides, `.git/`, and generated trees are never read | unit, through the ignore-policy repository | not read / read with the policy removed |
| Many oversized files are counted, not each listed | unit | bounded / one line per file |
| A binary file is counted, never matched | unit | counted / a match in it |
| `max_results` above 200 returns at most 200 | unit | 200 / more |
| A search dropped after its first poll has read only its first files | unit | reads stop / every file read |
| Tests pinning the old text: `repository_grep_tool_bounds_matches_and_line_length` (`50 matches across`), `worker_grep_code_reports_no_matches` (`No matches found`) | unit | migrated to the new text |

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
- 2026-12-16 — Approved by the user ("approve I-099, start S1"); S1 is
  T-428. Exploration: every turn, explorer, and worker builds `grep_code`
  from `koteli_agents::code_repository_tools_recorded`; the
  `koteli_infrastructure::tools::GrepCode` adapter (a 10,000-file cap with
  the same silent stop) is built nowhere, so it is left as found (deleting
  it is ask-first); no layer caps a tool result's size, hence the clamp; the
  agent policy does not read `.gitignore`.
- 2026-12-16 — S1 done (T-428): `6610625c` (`grep_code`), `a6fc7f09` (the
  clients' match count, found in S1), `6bdbae38` (docs). Unit and linked
  tests each seen failing; timings 0.17 s (this repository) and 0.58 s
  (20,000 files); P11 on LM Studio PASS in 135 s and 140,282 tokens with
  11 model calls (baseline: 432 s, 375k, 22 calls, then FAIL), each search
  naming its stop; gate green. Checkpoint for the user: whether
  `grep_code` should skip what the project's `.gitignore` ignores, as
  ripgrep does (needs the `ignore` crate in `koteli-agents` or a change to
  the agent policy, both ask-first), and whether to delete the unused
  `koteli_infrastructure::tools::GrepCode`. Next: S2 (P11 three times on
  each model, P1–P10, the greenfield prompt), after the checkpoint.
- 2026-12-16 — Checkpoint, the user: "yes to both, then start S2". S1b
  (T-429) before S2: `grep_code` reads the project's `.gitignore` files
  through the repository and skips what they ignore, each file's rules
  under its own directory, a deeper file's before a shallower one's, as
  ripgrep does (no `.git/info/exclude` or global excludes: the turn cannot
  read `.git/`, and the user's git config is not the project's), counting
  what it skipped in a note; the `ignore` crate joins `koteli-agents`, used
  only to match lines in memory; `koteli_infrastructure::tools::GrepCode`
  is deleted.
- 2026-12-16 — S1b done (T-429): `a7d85a2d` (`.gitignore`), `a1f6de59`
  (the unused adapter deleted), `95894c45` (docs). Unit tests and the
  linked test each seen failing first; gate green. Next: S2.
- 2026-12-17 — S2 done (T-430), [I-099 live](../../docs/quality/parity-baseline.md#i-099-live-2026-12-16):
  P11 2 of 3 on LM Studio (the failure: a turn repeating one refused
  `read_file` to the 250-call limit, its searches done), 3 of 3 on Kilo;
  no search answered "No matches" over unread files; P1–P10 all PASS,
  898 s against the baseline's 2,040 s; P12 FAIL (limit) on LM Studio,
  PARTIAL on Kilo. Exit criteria met but the review: next, S3.

- 2026-12-17 — S3 (T-431) review: two findings fixed (`e5709a6e`, a `!`
  rule never re-includes a file under an excluded directory, as git and
  rg; `620b55f0`, no "0 not reached"); one asked of the user: a file over
  1 MiB is read whole before it is skipped (2 GiB peak for a 2 GiB file),
  and its bytes stop the search at the read budget. Proposed fix: a
  provided `Repository::file_len` (default unknown), told by the working
  tree from its metadata and forwarded by the agent policy, the capability
  enforcer, the workspace overlay, and the entity check, so `grep_code`
  skips a file over the limit unread and outside the budget.
- 2026-12-17 — The user, on finding 1: "Fix in S3". Plan (T-431):
  `Repository::file_len(path) -> Result<Option<u64>>`, a provided method
  answering `None` (unknown) by default, as `empty_snapshot` falls back.
  Told without reading by `WorkingTreeRepository` and `FilesystemRepository`
  (metadata) and `InMemoryRepository`; answered from staged and pinned
  content by `WorkspaceRepository` and `StagedBase`; refused where
  `read_file` would be by `AgentIgnoreRepository` (the policy) and
  `CapabilityEnforcer` (read capability); passed through by
  `HandoffRepository`, `PinningRepository`, `LedgerRepository`, and
  `EntityCheckedRepository`, each on a production path (chat turn, worker,
  agent scope, validation). `grep_code` asks it before reading: a file over
  1 MiB is named unread and outside the read budget; an unknown size is
  read as before. Tests, each seen failing first: `grep_code` never reads
  an oversized file and reaches the files after it; a repository that
  cannot tell sizes still works; each store's and wrapper's answer; the
  default chat turn's tools over a real working tree (a 65 MiB file sorted
  first does not stop the search). Not a wire or persisted change: an
  added trait method with a default, so no implementor breaks.
- 2026-12-17 — S3 done (T-431): `e5709a6e`, `620b55f0`, `facdf258`,
  `dcb4a95a`; gate green. I-099 closed on its exit criteria under the
  user's "continue". This plan is complete.
