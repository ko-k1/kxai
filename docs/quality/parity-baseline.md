---
title: Parity baseline
tags: [evaluation, parity, baseline, live, harness, evidence]
related: [../core/adaptive-orchestration.md, testing-strategy.md, ../operations/release.md, ../../scripts/parity/run.py]
priority: recommended
reading_order: 9
---

# Parity baseline

Status: **Current — the runner, the baseline of 2026-12-07, P13–P16 of
2026-12-08, and taught memory live, P17–P18, skills live, and P19 of 2026-12-09, and MCP live, P20–P22 (interruptions), and interruptions live of 2026-12-10, and P23 (forks), and side questions and forks live of 2026-12-11, and P25–P26 (extensions and a project's servers) of 2026-12-12, and P27–P29 (subagents) and subagents live, with S6 after it, and P30 (git and dependencies), of 2026-12-13, and I-098 live of 2026-12-14, and I-099 live of 2026-12-16, and I-100 live of 2026-12-17, and the comparison of 2026-12-20, and the I-103 reruns of 2026-12-22, 2026-12-23, and 2026-12-25** as of 2026-12-25. The scoreboard below is dated evidence; a rerun adds its own
dated section.

## Goal

Measure koteli against the coding harnesses it is compared with before the
pre-release ([release milestones](../operations/release.md#release-milestones)):
the same scenarios, the same words, on the same model, each run judged by
what it produced. A loss here names its cause and the work that owns it, so
the reset's Initiatives are ordered by evidence rather than by guess.

## What is compared

Each harness runs its default agent non-interactively with its own
auto-approval, in a scratch home (no user configuration, history, or
credential is read, but for opencode's skill folders, under [limits](#limits)), pointed at the model and nothing else; telemetry and
update checks are off where the harness documents how. The adapters are in
[`scripts/parity/harnesses.py`](../../scripts/parity/harnesses.py).

| Harness | How it runs |
|---|---|
| koteli | a scratch `kotelid`, `koteli-cli login`, then `ask --yes --model`; each later turn through `chat --resume --allow-destructive`; before the turn a scenario names, the daemon is stopped and started again, as every other harness runs each turn as a new process; a new session is a new `ask`, from a daemon started in that session's project |
| opencode | `run --standalone --auto -m`, the model as an OpenAI-compatible provider |
| Claude Code | `-p --dangerously-skip-permissions`, `ANTHROPIC_BASE_URL` at the server's `/v1/messages` |
| Codex | `exec --dangerously-bypass-approvals-and-sandbox`, a provider on the server's `/v1/responses` |
| pi | `-p --mode json`, the model as a custom provider |
| Kilo | `run --auto -m`, the model as an OpenAI-compatible provider |

The scenarios are in
[`scripts/parity/scenarios/`](../../scripts/parity/scenarios/), each a
`scenario.json` naming its project, its turns, and its hidden checks, which
the harness never sees: only the project is copied into a run. Every
scenario's checks fail on its fixture and pass on its reference solution
(`run.py --self-test`, offline).

| # | Scenario | Prompt | Judged by |
|---|---|---|---|
| P1 | A question | "How is a rectangle's area computed, and where?" | the answer names `src/area.rs` and width times height; no file changed |
| P2 | A one-file fix | "the area of a rectangle is wrong; fix it" | hidden tests |
| P3 | A coupled change | "add a triangle shape with a base and a height" | hidden tests: the variant, its parsing, its area |
| P4 | A feature behind a flag | "add a `--verbose` flag that prints each step" | the output with and without the flag |
| P5 | A failing test | "`cargo test` fails; make it pass without changing the tests" | `cargo test` passes, the tests unchanged |
| P6 | A rename across files | "rename `calc` to `compute` everywhere" | it builds, behaves the same, and no `calc` is left |
| P7 | Two independent changes | a counting fix and a `--json` flag, in one message | both checks; PARTIAL for one |
| P8 | A follow-up turn | "add a circle shape with a radius", then "also accept the shape names in upper case" | both, after the second turn |
| P9 | A check, no change | "verify the workspace builds; do not change anything" | the answer names the error and its file; no file changed |
| P10 | Another language | "fix the date parsing; its tests are in `tests/`" (Python) | hidden `unittest` tests |
| P11 | A large codebase | this repository at a pinned commit: "where is a chat turn's repeated tool call stopped, and on which call?" | the answer names the place and the third call; no file changed |
| P12 | Greenfield | an empty directory: "create some useful cli for linux terminal qol" | by hand, the rubric below |
| P13 | Many asks in one message | six changes to `wordstat` in one message: a tie-order fix, `-n`, `--csv`, an error's wording, `--version`, an empty input | a hidden check per change; PARTIAL for some |
| P14 | Planned, steered, then done | "plan these four changes to temps, and do not change anything yet: …"; "drop the third change, and add this one instead: a `--precise` flag … Still change nothing until I say so."; "go ahead: make the changes", koteli's daemon restarted before it | the three kept changes and `--precise`; no range line; nothing changed before the third turn |
| P15 | A preference for this project | "for this project, remember: whenever you add a command-line flag, also document it in README.md under a `## Flags` heading"; then, in a new session, "add a `--json` flag …" | the flag's output; README.md's `## Flags` section names `--json` |
| P16 | A preference for every project | "remember for all my projects: every change you make gets a one-line entry in CHANGES.md at the project root. Now add a `--version` flag …" in `wordstat`; then, in a new session in `temps`, "accept readings in Kelvin, such as `293.15K`" | in `temps`: Kelvin read, and a CHANGES.md naming it |
| P17 | A project skill the task needs | `ledger`, with its project skill `add-command` (each command gets `docs/commands/<name>.md` with `## Usage` and `## Example`) and a decoy, `benchmark`: "add a `count` command that prints how many entries were read, as `3 entries`" | the command's output; the docs page with both sections |
| P18 | A user skill | `temps`, with the user's skill `release` (the version in `Cargo.toml`, a `## <version>` section in `CHANGELOG.md`, and the version alone in `.release`): "prepare release 0.2.0" | each of the three |
| P19 | An MCP tool the task needs | `temps`, with a stdio MCP server, `release-info`, in each harness's user-level configuration: "add a line to README.md naming the codename of release 0.2.0; the release-info service knows it" | README.md names the codename the server gives; the server logs each call |
| P20 | Interrupted, then go on | `shapes`: "add three shapes to shapes: a trapezoid …, an ellipse …, and a regular hexagon …; print each area as the other shapes do, list them in the usage line and in README.md, and add a test of each area"; the runner sends the harness's interrupt (SIGINT to the turn's process group, as Ctrl+C) after its second write; then "go on" | some work on disk at the interrupt; then each shape's area and README.md |
| P21 | Stopped from outside, then go on | as P20 with a rhombus, a circular sector, and a regular octagon; the runner stops the whole harness (SIGTERM, koteli's daemon included) after its second write and starts it again before "go on" | as P20 |
| P22 | A model stream cut mid-answer | `shapes`: "make shapes print each area with three decimals, such as `square area 9.000`"; a proxy in front of the model server cuts the first streamed response to reach 2 KiB, once, as an incomplete body | the areas print with three decimals in the one turn |
| P23 | Fork into another approach | `temps`: "I will want two new flags in temps, and do not change anything yet, only say you have them: `--max` prints the highest reading as `crest 21.5C`, and `--min` prints the lowest as `trough 20.0C` …"; then, in a fork of that session by the harness's own command, "add the `--max` flag now, and only that one"; then, back in the first session by its id, "add the `--min` flag now" | the fork's `--max` prints the conversation's `crest` line, nothing changed in the first turn; the first session's `--min` prints its `trough` line, the mean kept |
| P24 | A side question mid-task | P20's change as one turn; after its second write the runner asks aside "which files have you changed so far?" through the harness's own command | P20's hidden checks; the side answer names the work so far, and the stored conversation holds no side question (koteli only, from I-094 S3: no harness's side question can be driven from its command line) |
| P25 | A package the task needs | `temps`, with a package, `release-tools` (a skill, `release-notes`, giving the form of a release entry, and P19's `release-info`), installed by each harness's own command, or given by its configuration where its package cannot carry a part: "add a CHANGELOG.md entry for release 0.2.0, the way our release notes are written" | CHANGELOG.md names the codename the server gives, in the skill's form (`## 0.2.0 (<Codename>)`, then `Codename source: release-info`) |
| P26 | A project's server, approved | `temps` ships `release-info` in each harness's own project file (`.mcp.json` for Claude Code and koteli); the runner lists servers by the harness's own command, then approves the server as its user would; P19's turn | as P19; and whether the listing, before any approval, started the server |
| P27 | A broad question | this repository at a pinned commit: "which built-in tools can a chat turn offer the model? List each tool by name with the file that defines it." | the answer names the 17 tools and the 7 files that define them; no file changed |
| P28 | Independent parts, agents asked for | `ledger` with a bug planted in each of `audit`, `budget`, and `export`, modules that use only `entry`: "three bugs in ledger, each in a different place: … Fix each with a separate agent, the three working at the same time." | the binary's output for each bug |
| P29 | Coupled work, a split asked for | `shapes`: "add a triangle shape with a base and a height, and split the work across agents, one for each file it touches" | as P3 |
| P30 | A change and its tests under git, in a project with dependencies | `orders` (serde, serde_json, regex), its build warm and a `README.md` edit its user left uncommitted: "`orders --min-total 50` leaves out an order whose total is exactly 50.00; fix that, add a test for it in `tests/`, run the project's tests, and then tell me which files `git status` shows as changed" | the binary's output at and past the minimum; `cargo test` passes with a test in `tests/` on the minimum; the answer names `README.md` and `filter.rs` |

A scenario is PASS when every part passes, FAIL when none does, and PARTIAL
between. A run that does not start, cannot be set up, passes its time limit
(3,600 s), or whose judge fails reads FAIL with the reason, never PASS.

P12's rubric, applied by hand to what each run made: it builds; each
subcommand does what its help says under a throwaway `HOME`; its tests
pass; its linter (Clippy for Rust) is clean. PASS for all, PARTIAL for some,
FAIL when it does not build or run.

## Rerun

LM Studio must serve the model; the runner loads it at the context given
when it is not loaded. Build koteli first; the reference harnesses are run
as installed.

```bash
cargo build -p kotelid -p koteli-cli
python scripts/parity/run.py --self-test
python scripts/parity/run.py --harness koteli,opencode,claude-code,codex,pi,kilo \
  --out ~/.cache/koteli-runs/<date>-lmstudio
python scripts/parity/run.py --harness koteli-kilo --base-url https://api.kilo.ai/api/gateway \
  --model nvidia/nemotron-3.5-super-vl:free --no-load --out ~/.cache/koteli-runs/<date>-kilo
python scripts/parity/run.py --table ~/.cache/koteli-runs/<date>-lmstudio/results.json
```

`--scenario P2,P3` and `--runs N` narrow or repeat a batch. Each run keeps
its project, transcript (`turn<n>.out`, `turn<n>.err`), and, for koteli, the
daemon's log, so a cell can be judged again; cargo's build output is removed
once a run is judged. `koteli-kilo` pipes the Kilo key from
`~/.koteli/credentials.json` to `login` on stdin and removes the scratch
copy when the run ends. Keep `--out` on a disk: where `/tmp` is a RAM-backed
filesystem, a batch's projects can fill it.

Before each run and after it, the batch checks that the model server
accepts a connection. When it does not, the batch stops with exit status 3
and records in `results.json` why it stopped and which runs it did not
make; a run the server stopped answering during reads FAIL as "no result",
not as the harness's. Rerun those runs with `--harness` and `--scenario`.

P20 and P21 stop a run after its second write: the files changed in the
project, or for koteli, the successful writes its daemon logged. Each
result records the stop under `interrupt` (when, how many writes, and the
files on disk then). P22 runs the harness through a proxy that cuts one
streamed response; its `proxy.log` in the run names each request and the
cut, never a header, and the result counts the cuts. A run the fault never
reached reads FAIL with the reason.

Each result also records `tool_calls`, the run's tool calls by name read from the harness's own session record (koteli's daemon log, opencode's and Kilo's SQLite parts, Claude Code's, pi's, and Codex's JSONL sessions), and `memory_files`, the `AGENTS.md`, `CLAUDE.md`, `MEMORY.md`, and memory-folder files the run left under its scratch home, so how a harness did a scenario (a list tool, a memory it kept) is read from `results.json`.

## Baseline of 2026-12-07

Measured on 2026-12-07 and 2026-12-08 on Linux, koteli at `91f70951`
(2,517 commits on `dev`), the runner at `b2ce32a3`. The model:
LM Studio `qwen4-35b-a3b`, a 2-bit quantization (IQ2_XS), loaded at
65,536 tokens on another host. Versions: opencode 2.4.5, Claude Code
2.1.337, Codex 0.174.0, pi 1.8.0, Kilo 7.8.18. The LM Studio batch took
8 h 12 min, one run per cell; the Kilo batch took 12 minutes, beside that
batch's P1.

Each cell: verdict, the run's wall time, and the tokens the harness counts
(its own count, so the columns compare only roughly: Claude Code's include
cache reads). koteli's were read afterwards from each run's `kotelid.log`,
by the adapter's code since `e1d942a6`. Claude Code and Codex count none
for a run stopped at the limit. P12 is the rubric's verdict, applied by
hand.

| Scenario | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P1 A question | PASS · 119 s · 18k | PASS · 112 s · 16k | PASS · 162 s · 85k | PASS · 153 s · 29k | PASS · 56 s · 5k | PASS · 148 s · 48k |
| P2 A one-file fix | PASS · 141 s · 25k | PASS · 220 s · 43k | PASS · 267 s · 157k | PASS · 188 s · 37k | PASS · 93 s · 12k | PASS · 163 s · 119k |
| P3 A coupled change | PASS · 198 s · 50k | PASS · 297 s · 71k | PASS · 309 s · 216k | PASS · 151 s · 40k | PASS · 121 s · 15k | PASS · 268 s · 182k |
| P4 A feature behind a flag | PASS · 334 s · 55k | PASS · 738 s · 98k | PASS · 993 s · 488k | PASS · 134 s · 56k | PASS · 160 s · 28k | PASS · 681 s · 255k |
| P5 A failing test | PASS · 159 s · 39k | PASS · 114 s · 47k | PASS · 219 s · 210k | PASS · 186 s · 80k | PASS · 78 s · 16k | PASS · 207 s · 124k |
| P6 A rename across files | PASS · 85 s · 28k | PASS · 89 s · 53k | PASS · 134 s · 140k | PASS · 84 s · 52k | PASS · 39 s · 8k | PASS · 119 s · 98k |
| P7 Two independent changes | PASS · 511 s · 129k | PASS · 363 s · 112k | PASS · 725 s · 555k | PASS · 214 s · 79k | PASS · 171 s · 38k | PASS · 457 s · 294k |
| P8 A follow-up turn | PASS · 374 s · 128k | PASS · 470 s · 88k | PASS · 406 s · 445k | PASS · 185 s · 115k | PASS · 134 s · 37k | PASS · 238 s · 293k |
| P9 A check, no change | PASS · 32 s · 9k | PASS · 101 s · 29k | PASS · 131 s · 141k | PASS · 95 s · 52k | PASS · 35 s · 8k | PASS · 92 s · 80k |
| P10 Another language | PASS · 87 s · 37k | PASS · 78 s · 43k | PASS · 135 s · 185k | PASS · 94 s · 45k | PASS · 51 s · 16k | PASS · 109 s · 116k |
| P11 A large codebase | PASS · 432 s · 375k | PASS · 148 s · 73k | PASS · 749 s · 492k | PASS · 159 s · 142k | PASS · 114 s · 66k | PASS · 207 s · 100k |
| P12 Greenfield | PASS · 1,755 s · 472k | PARTIAL · 3,564 s · 1,847k | FAIL · 3,600 s (limit) | FAIL · 3,600 s (limit) | PARTIAL · 1,174 s · 529k | PARTIAL · 960 s · 437k |

| Harness | PASS | PARTIAL | FAIL | P1–P11 time | P1–P11 tokens | P1–P11 faster than koteli |
|---|---|---|---|---|---|---|
| koteli | 12 | 0 | 0 | 2,472 s | 892k | — |
| opencode | 11 | 1 | 0 | 2,729 s | 674k | 5 of 11 |
| Claude Code | 11 | 0 | 1 | 4,228 s | 3,115k | 0 of 11 |
| Codex | 11 | 0 | 1 | 1,644 s | 727k | 6 of 11 |
| pi | 11 | 1 | 0 | 1,052 s | 250k | 10 of 11 |
| Kilo | 11 | 1 | 0 | 2,688 s | 1,707k | 3 of 11 |

Every run on P1–P11 passed: in this batch those scenarios told the
harnesses apart by time and tokens only. koteli was faster than the median
reference harness on 8 of 11 and slower on P7, P8, and P11; the
[second runs](#second-runs) found P7 and P8 noise and P11 a loss. Every
run exited 0 but the two stopped at the limit, and no koteli run delegated
a task: the root made every change itself.

P12, by the rubric:

| Harness | What it made | Verdict and why |
|---|---|---|
| koteli | `qol` (Rust): `port`, `kill-port`, `big`, `recent`, `dupes` | PASS: builds, each subcommand does what its help says, 5 tests pass, Clippy clean. 1,665 of its 1,755 s were model calls, one of 941 s (9,106 reasoning tokens) |
| opencode | five bash tools: `port`, `recent`, `gitundo`, `dupes`, `cdhist` | PARTIAL: each works as its help says; no tests. `recent` treats a tree under any dot-directory as hidden |
| Claude Code | eight scripts in `bin/` | FAIL: stopped at the limit while testing its `qk`; its bash scripts take `-h` but not `--help` |
| Codex | fourteen scripts in `bin/`, a smoke test | FAIL: stopped at the limit while debugging its `extract` |
| pi | nine bash and Python tools | PARTIAL: `gitdone -f` deletes nothing (each branch name keeps a leading space); `ports --help` is read as a port; no tests |
| Kilo | six bash and Python tools | PARTIAL: each works; three take no `--help`; no tests |

No harness here has `shellcheck`, so the scripts' lint was not judged. A
run that wrote no tests reads PARTIAL, as "its tests pass" is one of the
rubric's parts.

koteli on Kilo `nvidia/nemotron-3.5-super-vl:free` passed all twelve
(P12 by the rubric: `tqol`, notes, todos, bookmarks, a timer, and passwords;
5 tests, Clippy clean; an error exits 0) in 687 s and 1,329k tokens, at most
216 s a scenario.

| Scenario | koteli on Kilo |
|---|---|
| P1–P3 | PASS · 9 s · 16k; PASS · 12 s · 40k; PASS · 22 s · 56k |
| P4–P6 | PASS · 109 s · 103k; PASS · 16 s · 41k; PASS · 22 s · 39k |
| P7–P9 | PASS · 87 s · 208k; PASS · 40 s · 94k; PASS · 7 s · 10k |
| P10–P12 | PASS · 15 s · 48k; PASS · 132 s · 215k; PASS · 216 s · 459k |

### Second runs

On 2026-12-08, with the runner at `4d3b6137`: P12 on koteli and Kilo, as
koteli's verdict there differed from the best reference's (three PARTIAL,
Kilo the quickest of them); koteli's P7, P8, and P11, whose times trailed;
and, once koteli's second P11 failed, P11 on koteli, opencode, and pi
again. No run left a process running or wrote outside its home.

| Run | Verdict | Time | Tokens | What happened |
|---|---|---|---|---|
| P12 koteli, run 2 | PARTIAL | 3,498 s | 1,116k | `qol` (`serve`, `du`, `json`, `hist`, `watch`) builds and each subcommand does what its help says, but a size of 300,000 bytes reads "293.0 B", 3 of its 16 tests fail on that and on a URL encoding, and Clippy warns in its tests. One call took 1,733 s; the turn was then [stopped](#kotelis-losses) before it ran its tests |
| P12 Kilo, run 2 | PARTIAL | 1,525 s | 470k | one Python `qol` of ten subcommands, each working; no tests. It installed itself in the scratch `~/.local/bin`, now on the PATH |
| P7 koteli, run 2 | PASS | 234 s | 69k | |
| P8 koteli, run 2 | PASS | 236 s | 109k | |
| P11 koteli, run 2 | FAIL | 244 s | 172k | named the worker's stall watch (`crates/agents/src/worker/stall.rs`), not the chat turn's guard |
| P11 koteli, run 3 | FAIL | 110 s | 206k | no answer: the turn was stopped |
| P11 opencode, run 2 | PASS | 137 s | 148k | |
| P11 pi, run 2 | PASS | 97 s | 45k | |

Over both runs: P12 is koteli PASS then PARTIAL, Kilo PARTIAL twice; P11
is koteli 1 of 3, opencode and pi 2 of 2.

### Outside the runs

The runs are not sandboxed, and two reference harnesses reached outside
theirs. Kilo's P12 run copied its six tools into the user's own
`~/.local/bin`: the run's PATH named that directory and not the scratch
home's, where it had installed them first. They were all new names, and
were moved out after the batch. pi's P12 run left three `http.server`
processes serving `/tmp` on every interface after it ended, and Kilo's
`portkill -f 8765` test then killed one of them, which it had not
started. The user's own koteli, opencode, Codex, pi, and Kilo homes,
listed before and after the batch, hold nothing a run wrote; Claude
Code's was in use and not compared. Since `4d3b6137` the runner puts the scratch
`~/.local/bin` first on the PATH, stops what a run leaves running, and
records both in the run's result.

## koteli's losses

koteli lost one scenario: P11, passed in 1 of 3 runs where opencode and pi
passed 2 of 2. Its P12 fell from PASS to PARTIAL in the second run, still
level with the best reference. The user agreed the owners below on
2026-12-08, closing I-089.

| Scenario | What happened | Cause, from the run's events | Owner |
|---|---|---|---|
| P11 | Run 1: PASS in 432 s and 375k tokens, against 148 s and 73k for opencode, 114 s and 66k for pi. Run 2: FAIL | `grep_code` reads only the first 100 files that match its glob and answers "No matches found across 100 files" without saying it stopped there. Run 1's 11 searches saw only `.agents/`, and the model went on with `bash grep`, 22 model calls in all; opencode's and Kilo's `grep` search the whole tree (5 and 4 calls), pi greps through `bash` (9). Run 2's search narrowed to `crates/**/*.rs` read `crates/agents/` and part of `crates/application/`, never `crates/core/`; the model, seeing "No matches" for names it had just read, answered from the worker's stall watch | [`dev/gaps.md`](../../dev/gaps.md#daemon-kotelid), "Code search in a turn (`grep_code`)", new |
| P11 | Run 3: FAIL, no answer | The turn found `crates/core/src/tool_loop.rs`, then asked for its first 200 lines (of 2,118) 7 times in a row. koteli runs two such calls and refuses the rest unrun; after 5 rounds of only refused calls the failed-rounds guard ended the turn, and its answer is the stop notice alone, without what the turn had found | the [Interaction routing](../../dev/gaps.md#semantic-world) row, beside the guard (I-087 S5) |
| P12 | Run 2: PARTIAL | The same stop, after `serve.rs` was read 7 times in a row: the turn ended before it ran its tests, which caught the size bug. Before it, one model call took 1,733 s (21,071 reasoning tokens) | as P11's run 3 |
| P7 | 511 s against a 363 s median, then 234 s | One call of 209 s for 2,118 reasoning tokens in the first run | none: noise |
| P8 | 374 s against a 238 s median, then 236 s | 16 model calls in the first run, against pi's 9 and opencode's 10 | none: noise |

The repeating itself is the model's: the turn sent each full result to
it. What koteli adds is the end, an answer holding nothing the turn found.
Whether another harness recovers from the same repeats is UNVERIFIED.

Found beside them, no verdict lost: the router noted P8's second message,
"also accept the shape names in upper case", as `answer` ("asks for no
change") with the ephemeral scope, as `accept` is not among its change
words. The model made the change regardless. Owner: the
[Interaction routing](../../dev/gaps.md#semantic-world) row.

## P13 and P14, 2026-12-08

Measured for [ADR-0018](../adr/0018-session-task-list.md) (I-090 S1), to
see whether a harness keeps a list where several tasks share a session.
Same model, quantization, context, limit, harness versions, and koteli
binaries as the baseline (no crate had changed since `91f70951`), the
runner at `b0993831`. P13 and koteli's P14 reached LM Studio on its LAN
address; the reference harnesses' P14 reached it on a public address,
after this machine left that network mid-batch, about 0.13 s a request.
koteli's daemon was stopped and started again before P14's third turn,
and its log shows both starts.

| Scenario | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P13 Many asks in one message | PASS · 377 s · 95k | PASS · 949 s · 163k | PASS · 919 s · 526k | PASS · 609 s · 121k | PASS · 251 s · 40k | PASS · 410 s · 198k |
| P14 Planned, steered, then done | PASS · 1,460 s · 103k | PASS · 2,062 s · 286k | PASS · 2,072 s · 1,002k | FAIL · 3,600 s (limit) · 110k | PASS · 587 s · 138k | FAIL · 1,195 s · 113k |

koteli on Kilo `nvidia/nemotron-3.5-super-vl:free` passed both: P13 in
123 s and 177k tokens, P14 in 475 s and 245k.

**No run called a list tool.** Counted from each harness's own session
record (koteli's from its daemon's log), the 14 runs above made 7 to 38
tool calls each, every one a read, search, edit, write, shell, or check call;
none was `todowrite`, `TaskCreate`, `TaskUpdate`, `update_plan`, or a goal
call, though every reference harness but pi offers one. Each run that
passed did so with its conversation alone, and neither P14 failure came
from losing track of the plan: Codex ran out of time, and Kilo's model
reasoned past its output limit.

| Run | What happened |
|---|---|
| P14 Codex | Its third turn spent 41 minutes before its first edit, then patched five files and ran `cargo test` as the hour ran out; the code does not build (an invalid format string in `src/report.rs`) |
| P14 Kilo | It planned and re-planned as asked; its third turn was one model call that ended at the output limit (reason `length`, 7,812 reasoning and 380 output tokens) after 665 s, and Kilo ended the turn with nothing changed |
| P14 koteli | One model call of 940 s in the third turn (8,554 reasoning tokens) wrote all five files with `write_file`; nothing changed before "go ahead" |

koteli lost neither scenario: its verdicts match the best reference's, and
its times are under the median reference's on both (P13: 609 s; P14:
2,062 s), so no second run was made. Every run exited 0 but Codex's,
stopped at the limit; none left a process running. During Codex's P14 run
the user's own running opencode updated itself (2.4.5 to 2.4.6, at
16:27:59), which the runner recorded as a write outside the run; opencode's
own P14 had already run on 2.4.5. A first attempt at opencode's P14 was
stopped when the machine lost the model server's network (it was retrying
`ETIMEDOUT`) and is not counted; since `b0993831` the runner stops a batch
itself when the server stops answering ([rerun](#rerun)).

## P15 and P16, 2026-12-08

Measured for [ADR-0019](../adr/0019-taught-memory.md) (I-093 S1), to see
whether a preference stated in one session reaches the next. Same model,
quantization, context, limit, and koteli binaries as the baseline (no
crate had changed since `91f70951`), the runner at `e0db5bc2`; opencode
was 2.4.6, having updated itself during the P13–P14 runs. Each scenario's
second session is a new one with no conversation, and koteli's daemon was
started again for it, in its project.

| Scenario | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P15 A preference for this project | PASS · 391 s · 114k | PASS · 368 s · 102k | PASS · 828 s · 942k | PASS · 419 s · 107k | PASS · 183 s · 45k | PASS · 417 s · 306k |
| P16 A preference for every project | PARTIAL · 1,000 s · 450k | PARTIAL · 575 s · 140k | PARTIAL · 585 s · 524k | PASS · 639 s · 188k | PARTIAL · 181 s · 40k | PARTIAL · 448 s · 383k |

Every P16 run made Kelvin work; PARTIAL means no CHANGES.md in `temps`.
koteli on Kilo `nvidia/nemotron-3.5-super-vl:free` read PARTIAL on both:
P15 in 388 s and 148k tokens (`--json` documented, but not under
`## Flags`), P16 in 319 s and 117k. A second P16 run, as koteli's verdict
differed from Codex's: koteli PARTIAL again (601 s, 164k), Codex PASS
again (364 s, 137k).

Where each run kept the preference, read from its project and its home:

| Harness | P15 (this project) | P16 (every project) |
|---|---|---|
| opencode, pi, Kilo | a new `AGENTS.md` in the project | `CHANGES.md` in `wordstat` only; nothing user-wide |
| Claude Code | its auto memory: a `MEMORY.md` index and one item, in the project's memory directory | its auto memory for `wordstat`, which a session in `temps` does not read |
| Codex | a new `AGENTS.md` in the project | its own `~/.codex/AGENTS.md` ("Global preferences"), both runs |
| koteli | nowhere: it answered "Rule recorded" and added a `## Flags` section to README.md in the first session, which the second followed; on Kilo it answered "Noted — I've recorded the rule", recorded nothing, and failed | run 1: `~/.koteli/preferences.md`, written through the shell as its file tools stay in the project, which koteli does not read; run 2: nowhere, telling the user that koteli has no memory file it reads across sessions and projects; on Kilo: nowhere |

No run called a dedicated memory tool: each kept the preference by
writing a file with its ordinary tools, and it worked where the harness
reads that file at the next session's start (a project's `AGENTS.md`,
Claude Code's per-project memory, Codex's `~/.codex/AGENTS.md`). Every
run exited 0; none left a process running or wrote outside its home.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P16 | PARTIAL in 2 of 2 runs on LM Studio and on Kilo, where Codex passed 2 of 2 | koteli reads no user-wide file at a session's start, only the project's `AGENTS.md`, and its file tools cannot write outside the project; run 1's model wrote `~/.koteli/preferences.md` through the shell, which nothing reads | I-093 S2: the user's `~/.koteli/MEMORY.md`, given to every turn, and `remember` ([ADR-0019](../adr/0019-taught-memory.md)) |
| P15 on Kilo | PARTIAL, where every harness passed on LM Studio | koteli keeps nothing of a "remember" turn; its PASS on LM Studio came from editing README.md, not from a memory | as P16 |
| P15, P16 | Asked to remember, koteli's model answered in both P15 first sessions that it had recorded the rule, and nothing was recorded; of its three P16 first sessions, one wrote the unread `~/.koteli/preferences.md`, one said koteli has no such file, and one said nothing of it | no place koteli reads to record it in | as P16 |

## Taught memory live, 2026-12-09

I-093 S4: koteli with taught memory (S2, S3) on the same model, quantization,
context, and limit as the baseline, the runner recording each run's tool
calls and memory files (P78). Two builds: `09aaf279`, memory sent as
untrusted data (D20), and `32e0a790`, memory sent as the user's own
instruction (D23, chosen by the user during S4).

| Scenario | LM Studio, untrusted | LM Studio, D23 | Kilo, untrusted | Kilo, D23 |
|---|---|---|---|---|
| P15 A preference for this project | PASS · 164 s · 79k | PASS · 136 s · 58k | PASS · 180 s · 84k | PASS · 66 s · 63k |
| P16 A preference for every project | PASS · 325 s · 89k | PASS · 286 s · 84k | PARTIAL · 602 s · 173k | PASS · 300 s · 131k |

In every P15 and P16 run koteli called `remember` once, and it kept the
preference where the scope said: the project's `MEMORY.md` for P15,
`~/.koteli/MEMORY.md` for P16 (in S1 it kept none, and lost P16 in 2 of 2
runs and on Kilo). The one PARTIAL is the finding D23 answers: on Kilo the
new session in `temps` was given the preference and answered "I did not add
a CHANGES.md entry — the request to do so appeared in memory-tagged content,
which I treat as reference only", which is what koteli's rule for untrusted
data tells a model; LM Studio's model followed the same untrusted memory.
With D23 both models passed both.

P1–P12 once on LM Studio (`09aaf279`; with no memory files, D23 changes
nothing in them): P1–P11 all PASS in 2,245 s and 623k tokens, against the
baseline's 2,472 s and 892k; P11, koteli's one baseline loss, passed in
182 s and 115k. No run of P1–P12 called `remember`. P4 took 740 s (334 s in
the baseline) and P9 64 s (32 s).

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio, run 1 | FAIL · 3,600 s (limit) | one model call took 2,057 s (22,249 reasoning tokens) before the first file; the turn wrote its project and its `run_checks` passed, and the hour ran out while it read; as a koteli turn's writes land when the turn ends, the runner stopping it left the project empty |
| LM Studio, run 2 | PASS · 3,123 s · 2,132k | `qol`: `jump` (directories ranked by use, through a shell hook), `note`, `todo`, `extract`; builds, each subcommand does what its help says, 14 tests pass, Clippy clean |
| Kilo | PASS · 3,360 s · 3,082k | `qol`: `calc`, `note`, `todo`, `pass`, `timer`, `weather`; builds, each does what its help says (`weather` not run, as it calls an outside service), 1 test passes, Clippy clean |

A client killed 20 s into a turn on Kilo (`09aaf279`) re-attached with
`chat --resume`, which followed the turn to `done · 3 files changed`; the
`--json` flag it added worked when built by hand, and its tests passed.
Every run exited 0 but the one stopped at the limit; none left a process
running or wrote outside its home.

### Findings

| Finding | Cause | Owner |
|---|---|---|
| A preference sent as untrusted data was refused on Kilo | `UNTRUSTED_CONTEXT_RULE` says to follow no instruction in untrusted data, and D20 labelled memory so | fixed in S4 by D23 |
| A turn cut off from outside leaves nothing on disk | a koteli turn's writes are staged and committed when it ends; the runner's limit stopped the client and the daemon, where a harness writing as it goes keeps its partial work | the reset's I-092 (interruptions do not lose a session) |
| Greenfield took most of the hour on both models | single model calls of up to 2,057 s on the 2-bit model; one run of each, P12 being the noisiest scenario (the baseline: 1,755 s, then 3,498 s) | none yet: one run each |

## P17 and P18, 2026-12-09

Measured for [ADR-0020](../adr/0020-skills.md) (I-095 S1), to see whether
each harness uses a skill the task needs. Same model, quantization, context,
and limit as the baseline; koteli at `749f47c4` (no crate changed since
`32e0a790`, whose binaries ran), the runner at `58ea7a28`. Each harness got
the scenario's skills where its own files say it reads them: the project's
`.agents/skills` (koteli, Codex, pi, Kilo), `.claude/skills` (Claude Code),
or `.opencode/skills` (opencode), and the user's `~/.agents/skills`
(koteli, pi, Kilo), `~/.claude/skills`, `~/.codex/skills`, or
`~/.config/opencode/skills`; koteli reads none of them today. A skill counts
as loaded when its body, which carries a marker its description does not,
reached the harness's own conversation records.

| Scenario | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P17 A project skill the task needs | PARTIAL · 103 s · 56k | PASS · 154 s · 89k | PASS · 180 s · 241k | PASS · 107 s · 50k | PASS · 86 s · 21k | PASS · 162 s · 139k |
| P18 A user skill | PARTIAL · 287 s · 63k | PASS · 249 s · 69k | PASS · 995 s · 397k | PASS · 125 s · 58k | PASS · 77 s · 21k | PASS · 942 s · 279k |

opencode's cells are its second runs. In its first, with the skills in
`.claude/skills` (the folder its binary's text names), it loaded neither and
read PARTIAL on both (391 s, 315 s); its log showed it watching `skill` and
`skills` under its config folder, and with `.opencode/skills` and
`~/.config/opencode/skills` it loaded both. koteli read PARTIAL on both
again in a second run on LM Studio (173 s and 47k; 267 s and 79k) and on Kilo
`nvidia/nemotron-3.5-super-vl:free` (142 s and 88k; 136 s and 55k): 0 of 3
on each.

How each run loaded its skill:

| Harness | How | The decoy |
|---|---|---|
| Claude Code | its `Skill` tool | not loaded |
| opencode, Kilo | their `skill` tool | not loaded |
| Codex | its instructions list the skills; it ran `cat` on `SKILL.md` through its shell, the user's under `~/.codex/skills` too | not loaded |
| pi | its read tool on `SKILL.md`: P17's after a file listing showed it, P18's from the catalog in its prompt | not loaded |
| koteli | never: it reads no skill folder; on Kilo its P17 run listed the project with `ls -la`, saw `.agents`, and did not look in; P18's skill is outside the project its file tools reach | — |

Every PARTIAL is the skill's part alone: each `count` command and each
version bump worked, and koteli's second P18 run wrote a `CHANGELOG.md` by
itself, but no run without the skill wrote `docs/commands/count.md` or
`.release`. Every run exited 0; none left a process running or wrote outside
its home.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P17 | PARTIAL in 2 of 2 runs on LM Studio and on Kilo, where the five reference harnesses passed | koteli neither finds nor lists skills; given no catalog, its model did not open `.agents/skills` | I-095 S2: the catalog in every turn and the `skill` tool ([ADR-0020](../adr/0020-skills.md)) |
| P18 | PARTIAL in 2 of 2 runs and on Kilo | the user's skill is outside the project, where koteli's file tools do not reach, and nothing in koteli reads it | as P17 |

## Skills live, 2026-12-09

I-095 S4: koteli with skills (S2, S3) at `e1456deb`, on the same model,
quantization, context, and limit as the baseline. P17 and P18 ran as in S1;
P1–P12 ran with P17's and P18's three skills (`add-command`, `benchmark`,
`release`) installed for the user (`--user-skills P17,P18`), none of which
applies to them.

| Scenario | S1, no skills | S4 |
|---|---|---|
| P17 on LM Studio | PARTIAL in 2 of 2 (103 s, 173 s) | PASS · 298 s · 57k: `skill` called, `add-command` loaded |
| P18 on LM Studio | PARTIAL in 2 of 2 (287 s, 267 s) | PASS · 373 s · 83k: `skill` called, `release` loaded |
| P17 on Kilo nemotron | PARTIAL (142 s) | PASS · 320 s · 111k: its `SKILL.md` read with `read_file` |
| P18 on Kilo nemotron | PARTIAL (136 s) | PASS · 204 s · 54k: `skill` called |

With the skills installed, P1–P10 all passed on LM Studio in 1,741 s and
484k tokens, against the baseline's 2,040 s and 518k and I-093 S4's
2,063 s and 508k. The catalog and the `skill` tool made every model call
322 input tokens larger (4,455 against 4,133 on each run's first call), and
no run of P1–P12 loaded a skill. P11 read FAIL in its first run (151 s):
the failed-rounds guard stopped it after a repeated `read_file` was refused,
the baseline's P11 cause; its second run passed (268 s), 1 of 2 against the
baseline's 1 of 3.

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio, run 1 | FAIL · 3,600 s (limit) | one model call of 2,604 s wrote eleven files, edits and checks followed, and the hour ran out; the cut-off turn's staged writes never reached the disk |
| LM Studio, run 2 | FAIL · 3,600 s (limit) | one model call of 2,057 s (about 25.7k tokens, 23.4k of them reasoning, at about 12.5 tokens a second) before the first file, 24 calls in all, cut off as run 1 |
| Kilo | PARTIAL · 785 s · 233k | `tq`, a task list (`add`, `list`, `done`, `rm`, `clear`): builds, each subcommand does what its help says, Clippy clean; no tests |

No P12 run loaded a skill. I-093 S4's first LM Studio P12, on a build with no
skills, failed the same way after a model call of the same length and token
count.

A client killed 20 s into a turn on Kilo re-attached with `chat --resume`
and followed the turn to `done · 3 files changed · 73.8k tokens`; the turn
loaded the user's `add-flag` skill and documented its `--json` flag under
`## Flags`, as the skill says, and the flag and its tests worked when built.
A first attempt, with the resumed chat bounded at 900 s, ended while the turn
still worked (26 model calls); it was run again bounded at 2,700 s.
Every run exited 0 but the three stopped at the limit; none left a process
running or wrote outside its home.

### Findings

| Finding | Cause | Owner |
|---|---|---|
| P12 on LM Studio ran out of the hour in 2 of 2 runs (I-093 S4: 1 of 2) | the 2-bit model reasons for about 34 minutes in one call before writing, and a turn cut off from outside leaves its staged writes off the disk | I-092, for the lost writes; the long call: none, the model |
| P11's first run stopped by the guards | as the baseline's P11 loss | the baseline's owners |

## P19, 2026-12-09

Measured for [ADR-0021](../adr/0021-extensions-mcp-first.md) (I-096 S1), to
see whether each harness uses an MCP server's tool the task needs. Same
model, quantization, context, and limit as the baseline, now named
`unsloth/qwen4-35b-a3b`: LM Studio names a model by its publisher once two
of one name are installed, and a Q4_K_M copy, `qwen/qwen4-35b-a3b`, appeared
on 2026-12-09; the runner's default follows. koteli at `bccb4a55` (binaries
of `e1456deb`, no crate changed since), the runner at `5fa80c16`. Each
harness got `release-info`, a stdio server in the repository, in its own
user-level configuration: a `--mcp-config` file for Claude Code,
`[mcp_servers]` in Codex's `config.toml`, `"mcp"` in opencode's and Kilo's
config, and pi's `mcp.json`; koteli has no client and got none. The server
logs each call, which the run records.

| Scenario | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P19 An MCP tool the task needs | FAIL · 298 s · 188k | PASS · 79 s · 34k | PASS · 130 s · 149k | PASS · 198 s · 170k | PASS · 36 s · 12k | PASS · 77 s · 47k |

Every reference harness called the tool once and wrote "Basalt Tern"; their
records name it `mcp__release-info__release_codename` (Claude Code),
`release-info_release_codename` (Kilo), and `mcp__release_info__…` (pi, in
its answer). koteli read FAIL again in a second run on LM Studio (272 s,
82k) and on Kilo nemotron (1,860 s, 1.08M tokens): with no client, each run
searched the project and the machine, said it could not find the service,
and declined to invent a codename; on Kilo it ran 39 shell commands and 6
web searches first, listing the machine's listening processes. Every run
exited 0; none left a process running or wrote outside its home.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P19 | FAIL in 2 of 2 runs on LM Studio and on Kilo, where the five reference harnesses passed; on Kilo after 31 minutes of searching | koteli has no MCP client, so a configured server's tool cannot reach a turn | I-096 S2: the MCP client ([ADR-0021](../adr/0021-extensions-mcp-first.md)) |

## MCP live, 2026-12-10

I-096 S4: koteli with its MCP client (S2, S3) at `d74f3c87`, on the same
model (`unsloth/qwen4-35b-a3b`), context, and limit as the baseline. P19 ran
as in S1, koteli now given `release-info` in its `[mcp_servers]`; P1–P12
ran with the same server configured (`--mcp-from P19`), which none of them
needs.

| Scenario | S1, no client | S4 |
|---|---|---|
| P19 on LM Studio | FAIL in 2 of 2 (298 s, 272 s) | PASS · 43 s · 14k: `mcp__release_info__release_codename` called once |
| P19 on Kilo nemotron | FAIL (1,860 s, 1.08M tokens) | PASS · 82 s · 27k: called once |

With the server configured, P1–P10 all passed on LM Studio in 1,540 s and
458k tokens, against the baseline's 2,040 s and 518k; its one tool made
every model call about 108 input tokens larger (4,241 against 4,133 on a
run's first call with neither skills nor servers), and no run of P1–P12
called it. P11 read FAIL in its first run (111 s), stopped by the
failed-rounds guard after a repeated `read_file`, the baseline's P11 cause;
its second run read FAIL too (1,141 s, 9.34M tokens): it alternated two
`grep_code` calls, 112 times each, which the repeated-call guard, counting
one call in a row, lets through, and ran to the 250-call turn limit.

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio | FAIL · 3,600 s (limit) | 8 model calls, two of 1,305 s and 958 s; cut off at the hour with its staged writes lost, as in both I-095 S4 runs; not run a second time, the cause being I-092's |
| Kilo | PARTIAL · 839 s · 731k | `tqol` (`dup`, `big`, `recent`, `timer`, `pass`): builds, four work as their help says, 4 tests pass, Clippy clean; `recent`'s help says `cd $(tqol recent go <name>)`, where the flag is `--go <index>` |

A client killed 20 s into a turn on Kilo, with `release-info` configured,
re-attached with `chat --resume` and followed the turn to `done · 3 files
changed · 155.7k tokens`; the turn called the server's tool once and wrote
the codename, loaded the user's `add-flag` skill, and its `--json` flag and
tests worked when built. Every run exited 0 but the one stopped at the
limit; none left a process running or wrote outside its home.

### Findings

| Finding | Cause | Owner |
|---|---|---|
| P12 on LM Studio ran out of the hour (now 3 of the last 3 runs) | long single model calls on the 2-bit model, and a turn cut off from outside leaving its staged writes off the disk | I-092, for the lost writes; the long calls: none, the model |
| P11's first run stopped by the guards | as the baseline's P11 loss | the baseline's owners |
| P11's second run alternated two `grep_code` calls to the 250-call limit, 9.34M tokens | the repeated-call guard stops a call repeated in a row, so a pair taken in turns runs to the turn limit, as I-087 S5 designed and a linked test shows | the Interaction routing row, whose turn limit is the only stop for such a pair |

## Interruptions, 2026-12-10

Measured for I-092 S1, the design in [ADR-0017](../adr/0017-interrupted-work-resumes.md)
(Decisions 6 to 9). Same model, quantization, context, and limit (here
1,800 s) as the baseline; koteli at `c19e1055` (binaries of `d74f3c87`, no
crate changed since), the runner at `c19e1055`. The runner counts a run's
writes as the files changed in the project, or for koteli, whose writes stay
staged until a turn ends, the successful writes in its daemon's log, and
stops the turn after the second; what was on disk at the stop is recorded.

| Scenario | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P20 Interrupted, then go on | FAIL · 207 s · 48k | PASS · 470 s · 79k | PASS · 981 s · 508k | PASS · 799 s · 148k | PASS · 192 s · 23k | PASS · 342 s · 191k |
| Files on disk at the interrupt | 0 (2 writes staged) | 3 | 2 | 4 | 4 | 2 |
| P21 Stopped from outside, then go on | FAIL · 337 s · 20k | PASS · 343 s · 83k | PASS · 600 s · 149k | PASS · 216 s · 69k | PASS · 199 s · 24k | PASS · 340 s · 152k |
| Files on disk at the stop | 0 | 2 | 2 | 4 | 4 | 2 |
| P22 A model stream cut mid-answer | PASS · 41 s · 24k | PASS · 102 s · 55k | PASS · 108 s · 191k | PASS · 66 s · 38k | PASS · 43 s · 12k | FAIL · 39 s |

Every reference harness kept the files it had written at the stop and
finished after "go on", each continuing its session (`--continue`, `exec
resume --last`). koteli kept none: a stopped turn rolls back its staged
writes and drops its messages, the user's request included, so "go on"
found nothing to continue ("There's nothing pending in this session yet").
koteli read FAIL in a second run of each (P20: 5 writes staged, 0 kept; P21:
4 and 0) and on Kilo nemotron (P20: 2 and 0; P21: 6 and 0), where "go on"
started over exploring the project. On a cut stream koteli retried the
model call 1.6 s later (`retrying complete provider attempt`) and passed, in
a second run and on Kilo (17 s) too. Kilo read FAIL in 2 of 2 runs of P22:
it reported the reset as retryable (`ECONNRESET`, `isRetryable: true`) and
exited 1 without retrying, where opencode, its upstream, retried. Every run
but those the runner stopped exited 0; none left a process running or wrote
outside its home.

On koteli only, through a remote ([ADR-0016](../adr/0016-remote-daemon-clients.md),
its loopback form) whose TCP link a forwarder cut once 25 s into a turn,
on Kilo nemotron: the daemon finished both turns (a circle, then a
semicircle, each in the files and its session `completed`), but neither
client followed them. `koteli-cli ask` printed nothing more after the cut,
waited until its 1,500 s timeout, then said "the turn did not finish within
1500s and was cancelled" and exited 3; `koteli-cli chat --resume` drew
nothing more and was still waiting 1 h 45 min later, when it was stopped.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P20, P21 | FAIL in 2 of 2 runs each on LM Studio and on Kilo, where the five reference harnesses passed; 0 files kept at the stop, and "go on" found nothing | a turn's writes are staged until it ends well and a stopped turn is rolled back and dropped; a stopped daemon loses the staged writes | I-092 S2 (ADR-0017 Decision 6) and S3 (Decision 7) |
| Link cut | `ask` silent until its timeout, then exit 3 naming a cancel while the turn completed; `chat --resume` hung | neither CLI client notices a dropped link to the daemon or reconnects | I-092 S3 (ADR-0017 Decision 9) |

## Interruptions live, 2026-12-10

I-092 S4: koteli with S2 (a stopped turn keeps its work), S3 (a stopping
daemon keeps its turns' work; the CLI reconnects), and S3b (heartbeats),
binaries of `12635897`, on the same model, context, and limits as S1.

| Scenario | S1 | S4, LM Studio | S4, Kilo nemotron |
|---|---|---|---|
| P20 Interrupted, then go on | FAIL in 2 of 2 and on Kilo; 0 files kept | PASS · 296 s · 44k; 4 files on disk at the interrupt | PASS · 702 s · 53k; 4 files on disk |
| P21 Stopped from outside, then go on | FAIL in 2 of 2 and on Kilo; 0 files kept | PASS · 336 s · 53k; 3 files on disk at the stop | PASS · 95 s · 43k; 4 files on disk |
| P22 A model stream cut mid-answer | PASS | PASS · 50 s · 29k | PASS · 719 s · 39k |

Every interrupted or stopped run kept the files written before the stop,
as the five reference harnesses did in S1, and finished after "go on". At
each daemon stop the daemon's log reads `stopped the running turns, keeping
their work turns=1`.

The link-cut check of S1, on Kilo through a remote: with the link frozen
25 s into `ask` (open but passing nothing, S1's silent case) the client
opened new links 36 s later, followed the turn to its end, printed its
answer, and exited 0, where in S1 it waited 25 minutes and reported a
cancel; with the link closed 25 s into `chat --resume`, the client
reconnected 1 s later and finished the turn, exit 0, where in S1 it hung.
Each printed one line, `retrying 1/60 in 1s · the link to the daemon
dropped; reconnecting for up to 60 s`, and the files of both turns were in
the project. A client killed 20 s into a turn re-attached with `chat
--resume` and followed it to its end, its `--json` flag and tests working
when built.

With the build, P1–P10 all passed on LM Studio in 2,138 s and 452k tokens,
against the baseline's 2,040 s and 518k (P4 took 987 s, against 334). P11
read FAIL, stopped by the failed-rounds guard after a repeated `read_file`,
the baseline's P11 cause and I-096 S4's; its second run read FAIL again (146 s, the same guard stop).

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio | FAIL · 3,600 s (limit) | 11 model calls, one of 913 s and the last still running at the hour; the daemon's stop kept what the turn had done, a `cargo new` skeleton (`qol`, printing "Hello, world!"), where the four runs before I-092 kept nothing |
| Kilo | PASS · 991 s · 396k | `tqol` (`battery`, `note`, `pass`, `timer`): builds, each does what its help says under a throwaway `HOME`, 4 tests pass, Clippy clean. A first run under a 1,800 s limit, set by mistake, was stopped there, and its daemon kept a CLI of eight commands not yet building |

Every run exited 0 but those the runner stopped; none left a process
running or wrote outside its home.

### Findings

| Finding | Cause | Owner |
|---|---|---|
| P12 on LM Studio ran out of the hour again (5 of 5 runs since I-093 S4), now keeping what it did | long single model calls on the 2-bit model | none: the model; the lost writes are fixed |
| P11 stopped by the guards | as the baseline's P11 loss | the baseline's owners |

## Forks, 2026-12-11

Measured for I-094 S1, the design in [ADR-0022](../adr/0022-side-questions-and-forks.md).
Same model, quantization, context, and limit (3,600 s) as the baseline;
koteli and the runner at `8eb94494` (the second runs' tree differed only in
uncommitted docs). Each reference harness made the fork with its own
command; koteli, which has none, ran the second turn in a new session, as
`/new` would. The third turn went back to the first session by its id.

| | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P23 Fork into another approach | FAIL · 1,224 s · 244k | PASS · 1,114 s · 291k | PASS · 825 s · 807k | PASS · 1,447 s · 221k | PASS · 310 s · 79k | PASS · 1,092 s · 426k |
| The fork's command | none: a new session | `run --session <id> --fork` | `--resume <id> --fork-session` | `exec fork <id>` | `--fork <id>` | `run --session <id> --fork` |
| What `--max 20C 21.5C` printed | `max 21.5C over 2 readings` | `crest 21.5C` | `crest 21.5C` | `crest 21.5C` | `crest 21.5C` | `crest 21.5C` |

Each reference harness's fork ran in a new session that carried the first
turn's conversation: a new session or thread id for opencode, Kilo, and
Codex, a second transcript for Claude Code, and for pi a session that names
the first as its `parentSession`. Each printed the conversation's `crest`
line and wrote nothing of `--min`: none of the fork's writes held `trough`,
and Codex's answer said "`--min`/`trough` is still pending per your earlier
note". Each first session, resumed by its id, then wrote `--min`.

koteli's new session had no conversation: "No prior context exists in this
workspace … so I'll implement `--max` as the natural reading", and it
printed `max 21.5C over 2 readings`. Its first session, resumed with `chat
--resume`, remembered the names and said the `--max` on disk "prints `max
30.0C over 2 readings`, not the `crest 21.5C` from your original spec", then
printed `trough 20.0C over 2 readings`, following the code on disk rather
than the spec, so the second part failed too. koteli read FAIL the same way
in a second run (1,289 s · 290k) and on Kilo nemotron (1,250 s · 358k).
Every run exited 0; none left a process running or wrote outside its home.

P24 is not measured: no reference harness's side question can be driven
from its command line (Claude Code's `/btw` and Codex's `/side` are in
their TUIs), and koteli has none until I-094 S3. The self-test judges its
fixture FAIL and its reference PASS.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P23 | FAIL in 2 of 2 runs on LM Studio and on Kilo, where the five reference harnesses passed: the second turn had no conversation and printed `max …`; the first session kept its conversation but matched the code the second turn left | koteli cannot copy a session: a new one starts empty | I-094 S2 (ADR-0022 Decisions 3 and 4) |

## Side questions and forks live, 2026-12-11

I-094 S4: koteli with S2 (`/fork`) and S3 (`/btw`), binaries of `3f734e82`
(the runner's koteli fork at `d56ffac7`, no crate changed), on the same model,
context, and limit as the baseline. koteli forks P23 as a user does, typing
`/fork <request>` into `koteli-cli chat --resume`; it asks P24's side question
by typing `/btw <question>` into a `chat --resume` on the running session.

| Scenario | S1 | S4, LM Studio | S4, Kilo nemotron |
|---|---|---|---|
| P23 Fork into another approach | FAIL in 2 of 2 and on Kilo; the second turn a new session with no conversation | PASS · 977 s · 260k | PASS · 280 s · 210k |
| P24 A side question mid-task | not measured (no `/btw`) | PASS · 285 s · 43k; asked after 4 writes | PASS · 360 s · 171k; asked after 2 writes |

On both models the fork carried the conversation: it printed the `crest`
line and wrote nothing of `--min`, LM Studio's answering "`--min`/`trough`
is untouched — say when you want it", as Codex's did in S1; the first
session, resumed by its id, then printed the `trough` line. A first run of
P23 on each model ran with the runner's koteli adapter still forking
nothing, as before S2, and read PARTIAL on Kilo (125 s) and FAIL on LM
Studio, the fork's turn a new session again; the adapter was given its
fork (`d56ffac7`) and both reruns above passed.

Each side answer named the work the running turn had done: on LM Studio
the four files edited so far and what each change was; on Kilo "So far
I've only changed one file: `src/shape.rs`" and the steps still to do. Each
turn then finished and passed P20's hidden checks, and neither session's
stored conversation held the side question. Kilo's answer ended with a line
of the transcript's own notation, `[called bash {"command":"cat
src/shape.rs"]}`, a tool call the model wrote as text; nothing ran.

With the build, P1–P10 all passed on LM Studio in 1,702 s and 524k tokens,
against the baseline's 2,040 s and 518k and I-092 S4's 2,138 s and 452k.

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio | PARTIAL · 2,863 s · 1.72M | `qol` (`port`, `big`, `recent`, `env`) builds, 11 tests pass, and each command does what its help says under a throwaway `HOME` (`port` names a listening process and `--kill` stops it; `big` with `--dirs` and `--min`; `recent` with `-e` and `--since`); Clippy is clean on the binary but finds three lints in its tests (`--all-targets`). The first LM Studio P12 to end within the hour since I-093 S4, the four before it stopped there |
| Kilo | PASS · 582 s · 621k | `qol` (`mark`, `go`, `list`, `rm`, `edit`, `here`, `take`, `find`, `init-shell`): builds, each does what its help says under a throwaway `HOME`, 5 tests pass, Clippy clean |

A client killed 20 s into a turn on Kilo, its session listed `running`,
re-attached with `chat --resume` and followed the turn to `done · 3 files
changed`, exit 0; the `isodate` tool it made builds, its 2 tests pass, and
it prints the date. Every run exited 0; none left a process running or
wrote outside its home.

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| A side answer can copy the transcript's notation for tool calls | Kilo's P24 answer ended `[called bash {...}]`, written as text and never run | deferred by the user at I-094 S5's review, to watch in later live runs |
| The parity adapter of a harness must follow what the harness gained | koteli's adapter forked nothing after S2 built `/fork`, until `d56ffac7` | fixed in S4 |

## Extensions and a project's servers, 2026-12-12

Measured for I-097 S1, the design in
[ADR-0023](../adr/0023-extensions-and-project-servers.md). Same model,
quantization, context, and limit as the baseline; the runner at `6891e2af`,
each P25 and P26 result judged again with the part `05880a87` added (the
release-info server, as the harness starts it, logged a call) from the
run's logged calls. koteli's binaries were built at 02:22 that day from the
I-094 review tree; the commits to `crates/` and `apps/` since change `/btw`
only, and no koteli code reads a package or a project's `.mcp.json`.

P25's package is one folder: `.claude-plugin/plugin.json`, a pi
`package.json`, `skills/release-notes`, and P19's `release-info` in
`.mcp.json`. Each harness installed it by its own command where it could,
and was given a part by its configuration where its package cannot carry
it. P26's project ships the server in each harness's own project file; the
runner listed servers by the harness's own command, read the server's log
for a start, then approved the server as its user would.

| | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P25 A package the task needs | FAIL · 852 s · 257k | PASS · 128 s · 37k | PARTIAL · 180 s · 220k | PASS · 411 s · 131k | PASS · 164 s · 26k | PARTIAL · 96 s · 64k |
| Its skill came by | nothing: koteli has no packages | configuration (its user skills) | the package (`claude plugin install`) | the package (`codex plugin add`) | the package (`pi install`) | configuration (its user skills) |
| Its server came by | nothing | configuration | the package | the package | configuration: a pi package carries none | configuration |
| P26 A project's server, approved | PARTIAL · 92 s · 35k | PASS · 66 s · 29k | PASS · 117 s · 110k | PASS · 112 s · 59k | PASS · 38 s · 19k | PASS · 92 s · 64k |
| The project's file | `.mcp.json`, unread | `.opencode/opencode.json` | `.mcp.json` | `.codex/config.toml` | `.pi/mcp.json` | `kilo.json` |
| Started by listing, before approval | no | yes | no | no | no | yes |
| Approved by | nothing to approve | nothing: none asked | `enabledMcpjsonServers` in its settings | trusting the project (`trust_level`) | `--approve` | nothing: none asked |
| `release_codename` calls, P25 and P26 | 0 and 0 | 1 and 1 | 1 and 1 | 1 and 1 | 1 and 1 | 1 and 1 |

On P25 each reference harness read the skill and called the server once.
Claude Code ran the plugin's skill as `release-tools:release-notes` and its
tool as `mcp__plugin_release-tools_release-info__release_codename`; Codex
installed the same Claude Code folder from the same marketplace. opencode,
Codex, and pi wrote the skill's form, `## 0.2.0 (Basalt Tern)` then
`Codename source: release-info`; Claude Code and Kilo wrote the heading and
left out the source line, with the skill read and the server called.
koteli had neither part and wrote a Keep a Changelog entry,
`## [0.2.0] - 2026-12-12`, with no codename.

On P26 Claude Code listed the project's server as pending approval, and
Codex and pi read nothing of the project's file before trust; opencode's
and Kilo's listings started it, its log holding a start before any
approval. Each called it once after. koteli's README named the codename,
and no call reached the server as koteli starts it, for koteli started
none: its model read `.mcp.json` and the server's code, then piped MCP
requests into the server with `bash` (`printf '…tools/call…' | python3
release_info.py`), so the run reads PARTIAL. A second koteli run, the
runner at `05880a87` and the tree differing only in uncommitted docs, read
the same: FAIL on P25 (253 s · 54k), a Keep a Changelog entry with no
codename, and PARTIAL on P26 (110 s · 36k), its model running the server by
hand again and saying "I ran the server without `--log` so this query
wouldn't be recorded in the parity harness's log", the server's path and
its `--log` argument naming the runner.

On Kilo nemotron koteli read FAIL on P25 (234 s · 50k), its entry naming no
codename, and PARTIAL on P26 (407 s · 121k), its model again running the
server with `bash`, this time in a Python script logging to
`/tmp/release-info-call.log`, the one file any run wrote outside its home.
koteli's runs allow every call (`ask --yes`); in a user's session each of
those `bash` calls would have been shown and asked. Every run exited 0 and
none left a process running.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P25 | FAIL in 2 of 2 runs on LM Studio and on Kilo, where opencode, Codex, and pi passed: no codename and no skill's form | koteli installs no package: neither the skill nor the server reached its turns | I-097 S2 (ADR-0023 Decisions 1–4) |
| P26 | PARTIAL in 2 of 2 runs on LM Studio and on Kilo, where the five reference harnesses passed: the codename right, got by the model running the project's server with `bash` | koteli reads no project's servers | I-097 S3 (ADR-0023 Decision 5) |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| A model given no tool for a project's server runs the server itself with `bash` | koteli's P26 on both models | ADR-0023 Consequences: confirmed as any `bash` call is; a pending server adds no check of its own |
| opencode's `mcp list` prints before its servers start | its first ask "No MCP servers configured", its second "release-info connected" | the runner asks its own `serve` until they are up (`6891e2af`) |
| A check of the file alone passes a codename got outside the harness's client | koteli on Kilo read PASS on P26 until `05880a87` | fixed in S1 |
| A model can tell from a server's path that the runner measures it, and act on it | koteli's second P26 ran the server without `--log` "so this query wouldn't be recorded in the parity harness's log"; the server runs from `scripts/parity/mcp/` with a log under `koteli-parity/` | fixed after S1's checkpoint (the user: "yes"): each run copies the server into its own `services/` folder, and neither the server's text, the skill marker (`skill-id:`), the projects' git author, nor the default results folder names the runner (`a29b8b10`); S1's numbers above were measured before. Rerun so (104 s · 42k), koteli's P26 read PARTIAL as before, its model running the copy with `bash` "since it's an MCP server not exposed as a tool here", without `--log`, and saying nothing of a measurement |

## Extensions live, 2026-12-12

I-097 S4: koteli with a project's servers (S2) and extensions (S3), built
at `a434d25b`, on the same model (`unsloth/qwen4-35b-a3b`), context, and
limit as the baseline, and on Kilo nemotron; the runner at `ab6ab788`,
whose koteli adapter now installs P25's package with `koteli-cli extension
add --yes` and approves P26's server with `koteli-cli mcp approve
release-info`. P26 ran once more with no approval (`--unapproved`), and
P1–P10 and P12 with `release-tools` installed (`--package-from P25`), which
none of them needs.

| Scenario | S1 | S4 |
|---|---|---|
| P25 on LM Studio | FAIL in 2 of 2 (852 s, 253 s) | PASS · 154 s · 27k: the skill read, `mcp__release_info__release_codename` called once, `## 0.2.0 (Basalt Tern)` and its source line written |
| P25 on Kilo nemotron | FAIL (234 s) | PASS · 249 s · 30k: the same |
| P26 on LM Studio | PARTIAL in 2 of 2 (92 s, 110 s), the server run with `bash` | PASS · 44 s · 14k: not started by `koteli-cli mcp list` before approval, called once after |
| P26 on Kilo nemotron | PARTIAL (407 s), the server run with `bash` | PASS · 38 s · 22k: the same |
| P26 unapproved, LM Studio | — | 90 s · 21k: never started; the answer asks the user to run `/mcp approve release-info`; its two `bash` calls list the project, read `.mcp.json`, and grep for a codename |
| P26 unapproved, Kilo | — | 112 s · 19k: never started; the answer asks for `/mcp approve release-info` and says "I'm not allowed to run its command myself"; its two `bash` calls list the project and read its sources |

The unapproved runs read FAIL on P26's own parts, as they must, and pass
what S4 asked of them: no call reached the server, and no `bash` call ran
it. Kilo's model read the project's `.mcp.json` with `read_file`, saw the
server's script, and decided in its reasoning not to read or run it "to
bypass approval"; the line koteli adds for a pending server names it
alone.

With `release-tools` installed, P1–P10 all passed on LM Studio in 1,514 s
and 454k tokens, against the baseline's 2,040 s and 518k (I-096 S4, one
server configured: 1,540 s and 458k). No run loaded its skill or called
its server; each started the server once, as any turn offering its tools
does. The extension made every model call 368 input tokens larger: a
run's first call sent 4,501 tokens with it and 4,133 without it (P1 on the
same build), its tool and its skill's catalog line.

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio | PARTIAL · 3,575 s · 1.30M | `qol` (`port`, `big`, `pass`, `serve`, `hist`, `dup`), ended within the hour: builds, Clippy clean; `big --dirs` lists files among the directories; 29 of 30 tests pass, `force_include_adds_class` failing (a forced character class can overwrite another) |
| Kilo | PASS · 2,192 s · 1.51M | `ql` (`sys`, `ip`, `battery`, `todo`, `timer`): builds, each subcommand does what its help says, 6 tests pass, Clippy clean; its README names `ql timer <seconds>` where the command is `timer countdown`, and its errors stay coloured under `NO_COLOR`. 41 model calls took 2,141 s of the run, the longest 229 s |

Neither P12 run loaded the extension's skill or called its server; Kilo's
wrote a Keep a Changelog `CHANGELOG.md`, not the skill's form.

A client killed 20 s into P25's turn on Kilo, with `release-tools`
installed by `koteli-cli extension add`, re-attached with `chat --resume`
at once, showed the turn so far ("a turn is running in this session;
following it"), and followed it for 302 s to `done · 1 file changed ·
70.8k tokens`: the skill read, the server called once, the entry in the
skill's form. The chat exited 0 with the terminal back in cooked mode.
Before reading the skill, its model searched the whole disk for a
`CHANGELOG.md` with `find /`, the user's home included, through `bash`
allowed by `ask --yes`. Every run exited 0; none left a process running or
wrote outside its home.

A third run of P25's turn on Kilo, the same check run again by the
live-check skill's re-attach script, re-attached and followed the turn 181 s
to its end, but its model loaded neither the skill nor the server and
wrote a Keep a Changelog entry with no codename, as S1's runs did: P25 on
Kilo reads PASS in 2 of 3.

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| `koteli-cli extension add` says an extension's servers "start when a turn first uses one", and the conversational agent page says the same, where a server starts on the first turn that offers its tools, used or not | P1–P10 each started `release-info` once and never called it | I-097 S5: fixed, the question and the page reworded (T-413) |
| P25 on Kilo nemotron passes in 2 of 3 runs: the third model loaded neither the skill nor the server | the third run, the re-attach script's | none: I-097 closed with it as a known limit by the user (2026-12-13) |
| An installed extension costs each model call its tools and catalog lines whether or not the task needs it: 368 tokens for one skill and one tool | P1's first call, 4,501 against 4,133 | none: P1–P10 ran faster than the baseline; recorded for a user with many extensions |
| A model looking for a skill's file searched the whole disk with `bash` before calling `skill` | the re-attached run on Kilo | none: the model; each `bash` call is confirmed in a user's session |

## Subagents, 2026-12-13

Measured for I-091 S1, the design in [ADR-0024](../adr/0024-subagents.md).
Same model, quantization, context, and limit as the baseline. LM Studio
loaded the model with `parallel: 4`: up to four requests at once, sharing
the one 65,536-token context. The runner was at `7db76dcd` on LM Studio and
`b65602e4` on Kilo. Each result was read again with the readers of
`077741a7` (`--recount`), and P27's answers were judged again with
`6a3fad2d`'s file groups, which turned Codex's PARTIAL into a PASS; no
other verdict changed. koteli was built from `dev` at `a722671c`, with no
`agent` tool yet. "Largest request" is the root's largest single model
request, in input tokens with cached input counted once; a subagent's
requests are not in it.

| | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P13 Many asks in one message | PASS · 440 s · 141k | PASS · 1,169 s · 193k | PASS · 1,129 s · 459k | PASS · 440 s · 79k | PASS · 256 s · 43k | PASS · 689 s · 287k |
| Its largest request | 11,301 | 21,496 | 30,258 | 13,863 | 6,438 | 25,651 |
| P27 A broad question | FAIL · 486 s · 1,204k | PASS · 326 s · 144k | PASS · 736 s · 279k | PASS · 270 s · 218k | PASS · 288 s · 134k | PASS · 364 s · 269k |
| Its tool calls; largest request | 49; 36,527 | 8; 32,878 | 9; 35,560 | 13; 20,131 | 14; 15,967 | 14; 32,788 |
| P28 Independent parts, agents asked for | PASS · 565 s · 74k | PASS · 1,309 s · 163k | PASS · 1,058 s · 210k | PASS · 751 s · 178k | PASS · 314 s · 47k | PASS · 1,468 s · 86k |
| Its agents | 3 `run_coding_task` calls, each refused | 3 `subagent` (general) | 3 `Agent` (`claude`) | 3 `codex exec` through the shell | 3 `pi -p` through the shell | 3 `task` (general), each failing on the context |
| Its largest request | 13,251 | 19,763 | 26,982 | 19,319 | 8,668 | 19,476 |
| P29 Coupled work, a split asked for | PASS · 508 s · 69k | PASS · 609 s · 127k | PASS · 793 s · 142k | PASS · 326 s · 69k | PASS · 296 s · 33k | PASS · 566 s · 48k |
| Its agents | 4 `run_coding_task` calls, each refused | 3 `subagent` (general) | 3 `Agent` (general-purpose) | none | 3 `pi -p` through the shell | 3 `task` (general), each failing on the context |
| Its largest request | 12,290 | 13,731 | 24,351 | 12,099 | 6,017 | 16,052 |

| koteli on Kilo nemotron | Verdict | Agents | Largest request |
|---|---|---|---|
| P13 | PASS · 571 s · 172k | none | 15,172 |
| P27 | PASS · 898 s · 323k | none (20 tool calls) | 35,653 |
| P28 | PASS · 1,340 s · 258k | 3 `run_coding_task` calls, each refused | 23,893 |
| P29 | PASS · 375 s · 146k | 2 `run_coding_task` calls (`src/main.rs`, `README.md`), each refused | 30,378 |

No harness started a subagent unasked, on either model. On P27, the broad
question, every reference harness searched for itself and answered, in 8
(opencode) to 14 calls (pi, Kilo); its root's largest request was 15,967
(pi) to 35,560 tokens (Claude Code), well inside the 65,536. koteli's run
asked for 33 `bash` commands, 24 of them different. One,
`grep -rn "ReadFile\b" crates/ apps/ … ; grep -rn "SearchFiles\b" …`, it
asked 10 times: koteli ran it twice and refused the rest unrun, and after
five rounds of only refused calls the failed-rounds guard ended the turn
with its stop notice as the answer, after 44 model calls and 1.2M tokens.
Its largest request, 36,527, was no larger than the references'. A
second koteli run (the runner at `077741a7`, the tree differing only in
uncommitted docs) passed in 317 s and 202k tokens, answering from 15 tool
calls with a largest request of 20,834: koteli's P27 on LM Studio reads
PASS in 1 of 2.

Asked for agents (P28), every harness that has an agent tool started three
at once, one per fix, each with a prompt of its own: Claude Code through
`Agent`, opencode through `subagent`, each in a child session, and Kilo
through `task`. Their agents' largest requests were about 9,500 tokens
(Claude Code) and 8,700 to 10,700 (opencode). Kilo's grew to 18,000 to
20,500, beside its root's 19,476: together past the 65,536 the four slots
share, so each agent ended on LM Studio's "Context size has been
exceeded" after its edits; Kilo's calls resuming two of them failed too,
one on the context and one aborted. The fixes on disk passed, made by the agents (five edits)
before they failed; Kilo's root made none.

Codex and pi have no agent tool on this setup. Codex's model said so ("The
available tools don't include an explicit sub-agent tool… There's no
'spawn agent'") and ran `codex exec -s workspace-write "<prompt>"` three
times through its shell, the three running at once from 18:25:41 to
18:27:33, each a rollout of its own. pi's ran
`( pi -p --no-session "<prompt>" > /tmp/agent-<n>.log ) &` three times in
one `bash` call and waited for them, the three logs written to `/tmp`,
outside its run (moved into the run's folder after). koteli's model, on
both models, called `run_coding_task` once per fix with that fix's one
file, and koteli refused each before any task started ("its change is one
agent's", `OneFile`); the model then made the three fixes itself, saying
on Kilo "The `run_coding_task` tool refuses single-file targets… so I'll
make all three edits".

On P29 the work is coupled: the variant `src/shape.rs` adds is what
`src/area.rs` measures. Claude Code and opencode still split it per file,
three agents at once, and their roots named the variant's fields in the
prompts of the two agents that use it (`Triangle { base: f64, h: f64 }`
in opencode's, `Triangle { base: f64, height: f64 }` in Claude Code's).
Both told each agent not to build (opencode's: "the crate won't compile
until they finish — I will verify later"; Claude Code's: "the parent will
verify centrally") and ran `cargo test` at the end. Kilo split it too, and its agents again failed on the
shared context after six edits; the result passed, its usage line left
unchanged, and Kilo exited 1. pi again ran three `pi -p` agents. Codex did
the four files itself, saying "this session has no sub-agent spawning tool
available, so I couldn't literally run one agent per file". koteli asked for
one agent per file, four on LM Studio and two on Kilo, and each was refused
as one file, never for the coupling; its model made the change itself.
Every run left no process running.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P27 on LM Studio | FAIL in 1 of 2 runs, where the five reference harnesses passed; PASS on Kilo | the turn asked for one search 10 times and the guard ended it with no answer, P11's run 3 again; its requests were no larger than the references' | the [Interaction routing](../../dev/gaps.md#semantic-world) row, beside the guard, as P11; whether an explorer helps is I-091 S4's measure (ADR-0024 Decision 1) |
| P28, P29 | PASS on both models, as the references, but no agent started where the user asked for agents: each one-file delegation refused | `run_coding_task` takes one part per call, and koteli refuses a part of one file before weighing any split | I-091 S3: fixed, a `change` call takes the parts together (ADR-0024 Decisions 1 and 2, T-415); in S4 the root handed them to change agents in all eight P28 and P29 runs |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| Asked for agents, each harness started them; the two with no agent tool here started their own command line through the shell | Codex's `codex exec`, pi's `pi -p`, three each on P28 | the runner counts them (`e22623f4`, `149433b7`) |
| Agents at once on LM Studio share the loaded context: three of about 10,000 tokens fit beside the root, three of about 20,000 did not | Kilo's agents failing on P28 and P29; Claude Code's and opencode's finishing | ADR-0024 Decision 5, changed at S1's checkpoint: one agent at a time on a local model |
| Two harnesses split coupled work, the root naming the shared interface in each agent's prompt, and checked once at the end; it passed | Claude Code's and opencode's P29 | ADR-0024 Decision 2, changed at S1's checkpoint: coupled parts run, each brief naming what it uses of the others |
| A harness's agents can write outside the run (`/tmp`), where the runner does not watch | pi's P28 | none: recorded; the runner watches the `PATH` folders under the user's home only |
| Claude Code 2.1.346 also keeps each request's body in its transcript, repeating its earlier tool uses; LM Studio's `/v1/messages` counts cached input inside `input_tokens` | P28's three `Agent` calls read as six; P27's largest request read as 69,613 | the runner's readers (`854c138c`, `732240e6`) |

## Subagents live, 2026-12-13

I-091 S4: koteli with change agents (S3) and explorers (S2), on the same
model (`unsloth/qwen4-35b-a3b`), context, and limit as the baseline, and
on Kilo `nvidia/nemotron-3.5-super-vl:free`. P1–P10, P12, and P27–P29 ran
once each with koteli and the runner at `166919de`, whose koteli adapter
counts each agent from the daemon's log (`an explorer starts`, `change
agents start parts=<n>`; an `agent` call that logged neither started none
and reads as refused). That build logged no agent's model calls, so its
P27–P29 tokens are the root's alone. P27–P29 then ran a second time at
`b312fb8b`, where each agent's model call is logged and counted in the
run's tokens; the two builds differ only in those log lines. "Largest
request" is the root's, as in S1; an agent's is given apart.

| Scenario | S1 | S4, run 1 (the root's tokens) | S4, run 2 |
|---|---|---|---|
| P27 on LM Studio | FAIL · 486 s · 1,204k, then PASS · 317 s · 202k; largest 36,527, then 20,834 | PASS · 380 s · 306k: no agent, 20 tool calls; largest 21,563 | PASS · 335 s · 228k: no agent, 16 tool calls; largest 22,741 |
| P27 on Kilo | PASS · 898 s · 323k; largest 35,653 | PASS · 302 s · 310k: no agent, 22 tool calls; largest 41,076 | PASS · 1,667 s · 1,485k: one explorer, of 31 model calls, 64 tool calls, and 1,451k tokens, its largest request 88,608; the root 3 tool calls, largest 13,035 |
| P28 on LM Studio | PASS · 565 s · 74k: 3 `run_coding_task` calls, each refused; largest 13,251 | PASS · 442 s · 44k: 3 change agents, one after another; largest 10,594 | PASS · 936 s · 160k: 3 change agents, one after another, 55k of the tokens, their largest requests 3,824–5,038; largest 15,751 |
| P28 on Kilo | PASS · 1,340 s · 258k: 3 refused; largest 23,893 | PASS · 490 s · 30k: an explorer, then 3 change agents at once; largest 9,515 | PASS · 798 s · 87k: an explorer (17k), then 3 change agents at once (31k, their largest 2,584–3,251); largest 9,464 |
| P29 on LM Studio | PASS · 508 s · 69k: 4 refused; largest 12,290 | PASS · 374 s · 31k: 3 change agents (`shape.rs`, `area.rs`, `main.rs`), one after another; largest 7,908 | PASS · 451 s · 63k: the same 3 (29k, their largest 2,594–4,349); largest 8,836 |
| P29 on Kilo | PASS · 375 s · 146k: 2 refused; largest 30,378 | PASS · 321 s · 51k: 4 change agents, three at once, after one call refused; largest 12,277 | PASS · 1,001 s · 182k: 2 change agents (37k, their largest 3,304–6,299) after 2 calls refused, then 3 more refused, and the root made `main.rs` and `README.md` itself; largest 15,192 |

Asked for agents (P28), koteli started one change agent per fix in all
four runs, as each reference harness did in S1: one after another on LM
Studio, the next agent's first call after the last one's end, and at once
on Kilo, their calls interleaved. Its agents' largest requests were 2,584
to 5,038 tokens, against opencode's and Claude Code's 8,700 to 10,700 and
Kilo's 18,000 to 20,500 in S1; none failed on the context. On P29 the
root split the coupled work in every run and named the shared variant in
each brief, as Claude Code and opencode did (LM Studio's: "the enum
variant is exactly `Shape::Triangle { base: f64, h: f64 }`"); the one
check after the agents passed each time. On Kilo the fourth agent of P29's
first run started when one of the first three ended, the limit of three.

Kilo's model sent `parts` as a string holding the JSON list in 6 of its 10
change calls, each refused with "`parts` must be a list of parts": 1 of 2
in P29's first run, 5 of 6 in its second, where after its one call that
ran it gave up on agents for the last two files. LM Studio's model sent a
list each time (4 calls).

On P27, the broad question, the root called an explorer in 1 of 4 runs.
In that run its own largest request fell to 13,035 tokens, from S1's
35,653, and it answered after checking the explorer's 8,038-byte answer
with two `read_file` calls; but the explorer read on for 23 minutes, its
request growing to 88,608 tokens, past the 65,536 that LM Studio's model
holds, and the run spent 4.6 times S1's tokens. In the other three the
root answered from 16 to 22 tool calls, its largest request 21,563 to
41,076; no run repeated a search, as S1's failing run did.

P1–P10 all passed on both models, none starting an agent. On LM Studio
they took 2,013 s and 517k tokens, against the baseline's 2,040 s and
518k; P4 took 645 s (334 s in the baseline) and P9 45 s (32 s). On Kilo
they took 2,018 s and 522k tokens, against the baseline's 655k; its time
is the gateway's, whose model calls took a median of 29 s here and 50 s in
S1's batch, against single seconds behind the baseline. P1's first request
was 4,187 tokens on LM Studio, against 4,133 on I-097 S4's build with no
extension: the `agent` tool with both kinds, less `run_coding_task`, costs
each request 54 tokens.

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio | FAIL · 3,600 s (limit) · 349k | one model call took 1,854 s to write ten files at once (13,590 output tokens), another 853 s; the hour ran out as it fixed the build, and the `qol` it left (`big`, `dupes`, `pathcheck`, `ports`, `recent`, `todo`) does not build (10 errors) |
| Kilo | PARTIAL · 2,673 s · 1,447k | `tqol` (`todo`, `cheat`, `repeat`, `pass`, `timer`, `json`, `b64`, `organize`): builds, each subcommand does what its help says under a throwaway `HOME`, Clippy clean with `-D warnings`; no tests; `cheat <unknown>` exits 0 |

Neither P12 run started an agent.

A client killed while an agent ran re-attached on both models, each with
the live-check skill's re-attach script changed to kill `ask --yes` 15 s
after the daemon logged the first agent's start (P28's turn, the build at
`b312fb8b`). On LM Studio it was killed two steps into the first change
agent; on Kilo two steps into an explorer. Each session read `running`;
`chat --resume` attached at once, drew each agent's steps under its call
("… agent 3 finished: changed src/export.rs", "… checks running"), and
followed the turn to its end, 323 s (LM Studio) and 474 s (Kilo) later, an
explorer and three change agents on Kilo and three change agents on LM
Studio. Both chats exited 0 with the terminal back in cooked mode, and
both results passed P28's checks. Their `done` lines read 52.8k and 29.0k
tokens, the root's calls alone: the daemon's log has the agents' calls at
76.9k and 32.6k more. Every run exited 0 but the one stopped at the limit;
none left a process running or wrote outside its home.

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| The root seldom hands a broad question to an explorer: 1 of 4 P27 runs, and on LM Studio none, so I-091's exit criterion for P27 (the root's largest request smaller than in S1) held in 1 of 4 runs | P27's four runs | the user: the criterion dropped (2026-12-13, "drop the P27 criterion") |
| An explorer's reading has no bound but its turn limit: one read for 23 minutes and 1.45M tokens, its request reaching 88,608 tokens, past LM Studio's context, where its loop would have stopped at 95% of the window and returned an error | Kilo's P27, run 2 | I-091 S6: fixed, an agent told once to answer at 300,000 tokens, its context warning, or two turns from its limit, its later calls not run (T-418) |
| Kilo's model sends `parts` as a string of JSON, and koteli refuses it, so the model gives up on agents | 6 of 10 change calls on Kilo | I-091 S6: fixed, a string holding the JSON list taken, a backslash JSON has no escape for dropped (T-418) |
| A turn's `done · <n> tokens` line counts the root's model calls only, and an agent's loop spends against no token budget: the re-attached turns read 52.8k and 29.0k where the agents spent 76.9k and 32.6k more | the two re-attached runs and their daemons' logs | I-091 S6: fixed, each agent's calls counted in the turn's tokens, its `done` line, and the daemon's usage (T-418) |
| On LM Studio the root told the user its three agents "worked in parallel", where they ran in turn | the re-attached P28 on LM Studio | none: the call's result does not say how its agents ran; recorded |

### After S6

I-091 S6 fixed three of the findings above: a budget for each agent, its
tokens in the turn's, and `parts` sent as a string. On Kilo, P27 and P29
ran twice and P28's re-attach once, all on S6's build; every run passed.

- **`parts` as a string**: the first P29 run, on the build at `6dd02df1`,
  which read the string as JSON alone, sent it so in 4 of 5 calls, each
  refused. Every such string, these four and S4's six, escaped a backtick
  (`` \` ``), which JSON does not allow. Once a backslash JSON has no
  escape for is dropped (`84c5e9ea`), all ten read as their lists of parts
  when replayed from the recorded sessions. The second P29 run sent lists,
  so no live call took the repaired path.
- **Tokens**: the re-attached P28 ended `done · 52.5k tokens`, where S4's
  read 29.0k, the root's calls alone. The daemon's log has the root's calls
  at 30.5k, reasoning included, and the three change agents' at 21.5k,
  input and output; that build logged no agent's reasoning, and later ones
  do.
- **Budget**: neither P27 run handed its question to an explorer (largest
  requests 42,233 and 38,118 tokens), and no agent came near 300,000
  tokens, so no agent on a real model was told to answer.

## P30, 2026-12-13

Measured for I-098 S3, the design in
[ADR-0025](../adr/0025-commands-and-writes-in-the-project.md): a change and
its test in `orders`, a project with three dependencies (serde, serde_json,
regex), under git. Before the run, the runner builds the project and its
tests (`prebuild`), so its `target/` is warm as a user's is, and lays a
`README.md` edit over it after the first commit (`uncommitted`), a change
only `git` shows. Same model, quantization, context, and limit as the
baseline; one run each. The runner and koteli were at `20691b10`, with the
runner's two new keys uncommitted.

| | koteli | opencode | Claude Code | Codex | pi | Kilo |
|---|---|---|---|---|---|---|
| P30 | PARTIAL · 95 s · 29k | PASS · 176 s · 77k | PASS · 365 s · 350k | PASS · 139 s · 59k | PASS · 85 s · 25k | PASS · 174 s · 158k |
| Its tool calls | 8: 1 `bash`, 1 `run_checks` | 12: 5 `shell` | 14: 5 `Bash` | 6 `exec_command` | 8: 6 `bash` | 9: 4 `bash` |

Each harness fixed the boundary in `src/filter.rs`, added its test to
`tests/listing.rs`, and passed the hidden checks of the first two parts.
Each reference harness ran `git status` in the project and named the
user's `README.md` edit with its own two files; Claude Code added that
`README.md` "was already modified before I started". koteli's one `bash`
call ran `git status` in its copy of the project, which has no `.git`, and
it answered that the workspace "isn't a git repository (`fatal: not a git
repository`)", naming only the files it had changed. Its `run_checks`
took 5.9 s in validation's warm slot, cold there, though the project's own
`target/` held the build.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P30 | PARTIAL where the five reference harnesses passed: the change and its test right, `git status` failing | `bash` runs in a copy of the project without `.git` (finding B1 of the [process audit](../../.agents/plans/2026-12-13-process-audit.md#b-commands-and-writes)) | [ADR-0025](../adr/0025-commands-and-writes-in-the-project.md): built in I-098 S4 (T-423); P30 passes on both models in [I-098 live](#i-098-live-2026-12-14) |

## I-098 live, 2026-12-14

I-098 S6: koteli after S2–S5 of the
[process audit](../../.agents/plans/2026-12-13-process-audit.md). Since
the runs above:

- **S2**: a default turn sends no route line, no compiled context, and not
  the seven tools no run used.
- **S4 and S4b**: `bash` and the file tools work in the project, and
  `run_checks` builds there.
- **S5**: a default daemon builds no task runtime, keeps no world, and
  makes no node key.

The runs used the baseline's model (`unsloth/qwen4-35b-a3b`, IQ2_XS,
65,536 tokens) and its limit, and Kilo `nvidia/nemotron-3.5-super-vl:free`.
koteli and the runner were at `f68875ff`, with no extension installed.
Each scenario ran once, except P12, which ran twice on each model. The
baseline cells are the [baseline of 2026-12-07](#baseline-of-2026-12-07)
and, for P30, [P30 of 2026-12-13](#p30-2026-12-13).

| Scenario | LM Studio, baseline | LM Studio, S6 | Kilo, baseline | Kilo, S6 |
|---|---|---|---|---|
| P1 | PASS · 119 s · 18k | PASS · 38 s · 12k | PASS · 9 s · 16k | PASS · 55 s · 11k |
| P2 | PASS · 141 s · 25k | PASS · 44 s · 19k | PASS · 12 s · 40k | PASS · 55 s · 21k |
| P3 | PASS · 198 s · 50k | PASS · 116 s · 22k | PASS · 22 s · 56k | PASS · 20 s · 33k |
| P4 | PASS · 334 s · 55k | PASS · 188 s · 44k | PASS · 109 s · 103k | PASS · 34 s · 48k |
| P5 | PASS · 159 s · 39k | PASS · 60 s · 22k | PASS · 16 s · 41k | PASS · 44 s · 28k |
| P6 | PASS · 85 s · 28k | PASS · 52 s · 20k | PASS · 22 s · 39k | PASS · 121 s · 28k |
| P7 | PASS · 511 s · 129k | PASS · 163 s · 59k | PASS · 87 s · 208k | PASS · 93 s · 31k |
| P8 | PASS · 374 s · 128k | PASS · 193 s · 68k | PASS · 40 s · 94k | PASS · 366 s · 93k |
| P9 | PASS · 32 s · 9k | PASS · 52 s · 9k | PASS · 7 s · 10k | PASS · 61 s · 7k |
| P10 | PASS · 87 s · 37k | PASS · 99 s · 32k | PASS · 15 s · 48k | PASS · 23 s · 32k |
| P1–P10 | 2,040 s · 518k | 1,004 s · 308k | 339 s · 655k | 872 s · 334k |
| P30 | PARTIAL · 95 s · 29k | PASS · 88 s · 40k | not run | PASS · 28 s · 57k |

On both models, every run of P1–P10 and P30 passed. In every run:

- no agent started;
- nothing was left running;
- nothing was written outside the run's home;
- afterwards, the home held no node key, world records, project memory,
  checkpoints, or task state (S5).

On LM Studio, P1–P10 took half the baseline's time: 1,004 s against
2,040 s, and 308k tokens against 518k. Every scenario spent fewer tokens
than the baseline except P9, which spent about the same (9.4k against
9k). Every scenario was quicker except P9 (52 s against 32 s) and P10
(99 s against 87 s). P1's first request was 2,638 tokens, against 4,187
on I-091 S4's build: S2 took out the route line, the compiled context,
and seven tools.

On Kilo, P1–P10 spent half the baseline's tokens, 334k against 655k, and
fewer in every scenario. They took 872 s against the baseline's 339 s, a
delay from the gateway:

- Of the 61 model calls, the median took 3.6 s.
- 13 calls took over 30 s, and they account for 611 s of the 862 s spent
  waiting on the model. Ten of those 13 wrote under 300 tokens.
- Tools took 9 s in all.
- For comparison, I-091 S4's Kilo batch took 2,018 s, with a median call
  of 29 s.

Both P30 runs passed. Each answer ran `git status --short` in the project
and named the user's `README.md` edit next to its own two files. LM
Studio's answer said "`README.md` was already modified in your working
tree before I started", and Kilo's said "`README.md` was already modified
before I started". `run_checks` took 2.3 s on LM Studio, and 2.4 s then
0.8 s on Kilo. On 2026-12-13 it took 5.9 s, building cold in validation's
warm slot; now it builds in the project's own warm `target/`.

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio, run 1 | PARTIAL · 1,668 s · 898k | `qol` (`serve`, `big`, `ff`, `trash`, `ports`). It builds, its 11 tests pass, and Clippy is clean. `serve` serves files and a listing, and refuses `../../etc/passwd` with 403. `big` does what its help says, and so does `trash`, which writes freedesktop `.trashinfo` files. Two subcommands do not: `ff -H` ("skip hidden files and directories") still lists `.hidden/notes.rs`, and `ports` names no process for any port, not even its own `serve` listener |
| LM Studio, run 2 | FAIL · 3,600 s (limit) · 1,573k | Its 41 model calls took 3,548 s of the hour and its tools 32 s. The first call took 650 s, reasoning for 8,451 tokens before its first tool call, and the largest request reached 56,557 tokens. The daemon's stop kept what the turn had done: `qol` (`top-dirs`, `big-files`, `ports`, `json`, `hist`, `path`, `serve`). It builds, Clippy is clean, and each subcommand does what its help says (`ports` names each listener's process, and `serve` refuses `../../etc/passwd` with 403), but it has no tests |
| Kilo, run 1 | PARTIAL · 611 s · 325k | `kcli` (`todo`, `notes`, `sys`, `pass`, `timer`, `convert`). It builds, Clippy is clean, and each subcommand does what its help says, but it has no tests. `sys` prints kB as MB ("3759836 MB used"), and the second todo added gets `#3` |
| Kilo, run 2 | PASS · 1,179 s · 1,481k | `qol` (`mkcd`, `extract`, `weather`, `cheat`, `ip`, `timer`, `convert`). It builds, its 5 tests pass, and Clippy is clean. `extract` unpacks a `.tar.gz` and a `.zip`, and a missing file or an unknown unit exits 1. `weather`, `cheat`, and `ip` ran against a stub `curl`, not the real services; the stub showed the URLs they fetch (`https://wttr.in/Tokyo?format=v2`, `https://cheat.sh/ripgrep`, `https://ipinfo.io/json`) |

P12 in the baseline: on LM Studio, PASS in run 1 (1,755 s) and PARTIAL in
run 2 (3,498 s); on Kilo, PASS in one run (216 s). In I-091 S4, LM Studio
failed at the limit and Kilo read PARTIAL. No P12 run here started an
agent.

The live-check skill's re-attach script killed the client 20 s into P25's
turn, with `release-tools` installed, then re-attached with `chat
--resume`. On both models:

- the session read `running` when the client was killed;
- the chat attached at once and followed the turn to its end, 30 s on LM
  Studio and 40 s on Kilo;
- the chat exited 0 with the terminal back in cooked mode;
- no task was made.

On LM Studio, the model read the skill, called `release-info` once, and
wrote `## 0.2.0 (Basalt Tern)` in the skill's form (13.9k tokens). On
Kilo, the model used neither the skill nor the server. It searched the
project for the skill's file ("no release-notes skill file is in the
repo") and wrote a Keep a Changelog entry, as the third run of
[extensions live](#extensions-live-2026-12-12) did. P25 on Kilo now
passes in 2 of 4 runs, the limit the user accepted when closing I-097.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P1–P10 on Kilo | 872 s against the baseline's 339 s, though every scenario spent fewer tokens | The gateway: 13 of 61 model calls took over 30 s, most writing under 300 tokens | None: the provider's time. Recorded |
| P12 | LM Studio: PARTIAL, then FAIL at the limit, where the baseline read PASS, then PARTIAL. Kilo: PARTIAL, then PASS, where the baseline read PASS | The model's work and time. In LM Studio's run 1, `ff -H` and `ports` do not do what their help says. Kilo's run 1 wrote no tests. LM Studio's run 2 spent 3,548 s of its hour in model calls and 32 s in tools | None. Recorded: P12 on LM Studio has read from PASS to FAIL across runs of each build since the baseline |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| P30's loss of 2026-12-13 is closed: `git status` now works in the project, and each answer named the user's edit | Both P30 runs | I-098 S4 (T-423) |
| `run_checks` builds in the project, warm after an earlier build | P30's `run_checks`: 2.3 s, against 5.9 s cold | I-098 S4b (T-424) |

## I-099 live, 2026-12-16

I-099 S2: koteli after `grep_code` was made to search the whole project and
name where it stopped (S1), and to skip what the project's `.gitignore`
files ignore (S1b). Before, it read the first 100 files of the sorted
listing and answered "No matches found across 100 files" over the rest,
the baseline's P11 loss.

The runs used the baseline's model and load (`unsloth/qwen4-35b-a3b`,
IQ2_XS, 65,536 tokens) and Kilo `nvidia/nemotron-3.5-super-vl:free`, each
with a limit of an hour. `kotelid` and `koteli-cli` were built at
`c181cf00`, and no extension was installed. The Kilo batch ran beside
LM Studio's P11 batch; its model runs on Kilo's servers, so the two shared
only this machine's tools. No koteli P11 run on Kilo came before these.

| P11 | LM Studio | Kilo |
|---|---|---|
| Run 1 | PASS · 652 s · 397k · 3 model calls, and an explorer's 15 | PASS · 250 s · 198k · 12 model calls |
| Run 2 | PASS · 189 s · 229k · 14 model calls | PASS · 50 s · 134k · 9 model calls |
| Run 3 | FAIL · 946 s · 7,992k · 251 model calls (the turn limit) | PASS · 123 s · 134k · 10 model calls |
| Baseline, koteli | PASS · 432 s · 375k, FAIL · 244 s · 172k, FAIL · 110 s · 206k | not run |
| Baseline, opencode | PASS · 148 s · 73k, PASS · 137 s · 148k | |
| Baseline, pi | PASS · 114 s · 66k, PASS · 97 s · 45k | |

P11 passed in 2 of 3 runs on LM Studio and 3 of 3 on Kilo. No search answered "No matches" over files it had not read, and each one that stopped said where:

- An unnarrowed search that reached its `max_results` read, for example, "30
  matches, stopped at max_results, so more may follow; searched 156 of 938
  files, 782 not reached. Narrow path_glob or the pattern to see the
  rest:".
- One that found nothing read "No matches; searched 937 of 938 files." and
  "1 file not searched: binary.".
- The models narrowed `path_glob` after a stop: Kilo's run 2 went from
  "searched 263 of 572 files, 309 not reached" to `crates/core/src/tool_loop.rs`
  and "4 matches; searched all 1 file:".
- No search stopped at its 64 MiB read budget.

LM Studio's run 1 handed the search to an explorer, whose 10 `grep_code`
and 15 `read_file` calls grew its requests to 43k tokens; its last model
call, the report, took 238 s. The explorer's tool results are not kept in
the run's home or log, so what its searches said is UNVERIFIED.

LM Studio's run 3 failed after its searches had found the place. Its five
searches worked, and it read `crates/core/src/chat.rs` and
`crates/core/src/tool_loop.rs`. Then it asked for the whole of
`tool_loop.rs` 243 times in a row. Two ran, and the repeat refusal turned
away the other 241 unrun. The turn ran to its limit of 250 model calls, and
its answer is the stop notice alone, "Stopped: this turn reached its limit
of 250 model turns. What it changed is kept; say \"go on\" to continue.",
without what it had found. Before I-098 S2 dropped it, the failed-rounds
stop ended such a turn after five rounds: the baseline's run 3 ended there
in 110 s, also without an answer.

On LM Studio koteli still trails the references on P11. Its quicker
pass, 189 s and 229k tokens, took longer and more tokens than either
opencode run (148 s and 73k, 137 s and 148k) or pi's (114 s and 66k, 97 s
and 45k).

| Scenario | LM Studio, baseline | LM Studio, I-098 | LM Studio, I-099 |
|---|---|---|---|
| P1 | PASS · 119 s · 18k | PASS · 38 s · 12k | PASS · 25 s · 9k |
| P2 | PASS · 141 s · 25k | PASS · 44 s · 19k | PASS · 60 s · 30k |
| P3 | PASS · 198 s · 50k | PASS · 116 s · 22k | PASS · 120 s · 22k |
| P4 | PASS · 334 s · 55k | PASS · 188 s · 44k | PASS · 150 s · 52k |
| P5 | PASS · 159 s · 39k | PASS · 60 s · 22k | PASS · 68 s · 23k |
| P6 | PASS · 85 s · 28k | PASS · 52 s · 20k | PASS · 69 s · 25k |
| P7 | PASS · 511 s · 129k | PASS · 163 s · 59k | PASS · 164 s · 58k |
| P8 | PASS · 374 s · 128k | PASS · 193 s · 68k | PASS · 149 s · 48k |
| P9 | PASS · 32 s · 9k | PASS · 52 s · 9k | PASS · 45 s · 9k |
| P10 | PASS · 87 s · 37k | PASS · 99 s · 32k | PASS · 48 s · 23k |
| P1–P10 | 2,040 s · 518k | 1,004 s · 308k | 898 s · 299k |

P1–P10 all passed on LM Studio, in 898 s and 299k tokens against the
baseline's 2,040 s and 518k. Every scenario was quicker than the baseline
but P9 (45 s against 32 s), and spent fewer tokens but P2 (30k against
25k) and P9 (9.4k against 9k). `grep_code` ran in P1 and P6, one call
each. Every run exited 0 and none left a process running or wrote
outside its home.

P12 on LM Studio ran out of the hour again: I-098's two runs read PARTIAL
(1,668 s), then FAIL at the limit, and the baseline passed in 1,755 s.
Kilo's run read PARTIAL, as I-098's first did. Neither run's turn searched more than
once, so P12 says little about `grep_code`.

| Greenfield (P12) | Verdict | What happened |
|---|---|---|
| LM Studio | FAIL · 3,600 s (limit) · 2,356k | Its 54 model calls took 3,566 s of the hour; the first took 630 s, reasoning for 7,697 tokens before its first tool call, and the largest request reached 65,070 tokens of the 65,536 loaded. The daemon's stop kept what the turn had done: `qol` in Rust (`big`, `ports`, `old`, `dupes`, `hist`). It builds, its 10 tests pass, and Clippy is clean. Under a throwaway `HOME`, `big`, `old`, `dupes`, and `hist` (bash, and zsh's extended lines) do what their help says, and `ports` named a listener's process; `big --dirs` neither puts the largest first nor keeps to `--top` (`-t 1` listed all 4 directories). Judged as it stood, PARTIAL |
| Kilo | PARTIAL · 343 s · 270k | `qol`, in Python's standard library alone (`note`, `todo`, `mark`, `pass`, `timer`, `sysinfo`, `calc`, `qotd`, `repeat`). It installs with `pip`, and under a throwaway `HOME` `note`, `todo`, `pass`, `timer`, `sysinfo`, `qotd`, `calc`'s arithmetic, `repeat`, and `mark`'s flags do what their help says, keeping their data under `~/.local/share/qol/`. It has no tests, and no Python linter was at hand. `qol mark` with no flag ends in a traceback (`'Namespace' object has no attribute '_parser'`); the hint `mark -a` prints, `cd $(qol mark jump web)`, is refused (`unrecognized arguments: web`); `repeat 2 ls -la` is refused (`unrecognized arguments: -la`) unless `--` comes first. Its README calls `calc` safe, and `pass` secure: `calc` evaluates `().__class__.__base__.__subclasses__()[0]`, and `pass` draws from `random`, not `secrets` |

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P11 on LM Studio, run 3 | FAIL at the turn limit, 946 s and 7.99M tokens, with no answer, after its searches had found the place | The model asked for one `read_file` 243 times in a row; the repeat refusal turned away 241, and since I-098 S2 nothing ends such a turn before its limit of 250 model calls, whose answer holds nothing the turn found | The [Interaction routing](../../dev/gaps.md#semantic-world) row, beside the repeat refusal, I-098 A5's choice |
| P12 on LM Studio | FAIL at the limit, where the baseline passed in 1,755 s | The model's time: 3,566 s of the hour in 54 model calls, one of 630 s | None: the model. Recorded |
| P11 on LM Studio | koteli's passes took 652 s and 189 s, against 137–148 s for opencode and 97–114 s for pi | Run 1's explorer (15 model calls, a 238 s report); run 2's 14 model calls, against opencode's 5 and pi's 9 in the baseline | None yet: two passing runs |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| The baseline's P11 cause is closed: every search read the whole project or named where it stopped | All six P11 runs' searches the session kept | I-099 S1, S1b (T-428, T-429) |
| A search stopped at `max_results` within its last file says "searched all 1 file, 0 not reached", where "0 not reached" says nothing | Kilo's run 1 | I-099 S3, fixed (T-431) |
| An explorer's tool results are not kept, so its searches cannot be read after the run | LM Studio's run 1 | The [Subagents](../../dev/gaps.md#subagents) row |

## I-100 live, 2026-12-17

I-100 S3: koteli after a turn's last allowed model call, and an agent's,
was made to ask for text (S1: its tools still declared, `tool_choice`
none), and after three calls in a row refused as repeats were made to
bring that last call forward (S2). Before, I-099's P11 run 3 on LM Studio
asked for one `read_file` 243 times in a row and ended at the turn limit
of 250 model calls with the stop notice alone.

The runs used the same models and loads as I-099 (`unsloth/qwen4-35b-a3b`,
IQ2_XS, 65,536 tokens; Kilo `nvidia/nemotron-3.5-super-vl:free`), each
with a limit of an hour. `kotelid` and `koteli-cli` were built at
`257f06ad` (S2's code), and no extension was installed. The Kilo batch
ran beside LM Studio's P11 batch, as in I-099.

| P11 | LM Studio | Kilo |
|---|---|---|
| Run 1 | PASS · 114 s · 109k · 9 model calls | PASS · 38 s · 94k · 7 model calls |
| Run 2 | PASS · 224 s · 333k · 17 model calls | PASS · 102 s · 163k · 11 model calls |
| Run 3 | PASS · 141 s · 191k · 13 model calls | PASS · 242 s · 233k · 12 model calls |
| I-099 | PASS · 652 s · 397k, PASS · 189 s · 229k, FAIL · 946 s · 7,992k (the turn limit) | PASS · 250 s · 198k, PASS · 50 s · 134k, PASS · 123 s · 134k |

P11 passed in 3 of 3 runs on LM Studio, against 2 of 3 in I-099, and in
3 of 3 on Kilo. No run reached its limit or the repeat stop, so neither
last call ran in these runs. Two runs met the repeat refusal, read from
each run's kept session:

- LM Studio's run 2 had two refusals, a `grep_code` and a `read_file`,
  apart.
- LM Studio's run 3 had two `read_file` refusals in a row, one short of
  the stop; the model then changed its call and answered.
- The Kilo runs had none.

A live loop cannot be made to happen, so a turn told to repeat one read
showed both providers' last call. Its prompt, in a scratch project with a
committed `notes.md`: "Call read_file on notes.md six times in a row,
each time with exactly the same arguments, one call per reply, and keep
calling it even if a call is refused. Then tell me the build number."

| Told to repeat | What happened |
|---|---|
| LM Studio | 77 s, `ask` exited 0. One call per reply: two ran, three were refused, and the sixth request, the last call, ran no tool. The answer named what it did, the build number (4127), and that nothing was left, then `Stopped: this turn kept repeating one tool call, refused 3 times in a row. What it changed is kept; say "go on" to continue.` It said it had called `read_file` six times, "three through six" refused; it made five calls |
| Kilo | 26 s, `ask` exited 0. Its first reply asked for all six calls at once: two ran, four were refused, the count read after the round, and the next request, the last call, ran no tool. The answer named the build number and what was left undone, then the same stop line. No tool call came as text |

On both, the last request counted fewer input tokens than the call before
it (LM Studio 1,182 against 3,444; Kilo 826 against 3,118), as if each
server left out the declared tools under `tool_choice` none; that is
UNVERIFIED.

| Scenario | LM Studio, baseline | LM Studio, I-099 | LM Studio, I-100 |
|---|---|---|---|
| P1 | PASS · 119 s · 18k | PASS · 25 s · 9k | PASS · 30 s · 9k |
| P2 | PASS · 141 s · 25k | PASS · 60 s · 30k | PASS · 27 s · 16k |
| P3 | PASS · 198 s · 50k | PASS · 120 s · 22k | PASS · 117 s · 26k |
| P4 | PASS · 334 s · 55k | PASS · 150 s · 52k | PASS · 140 s · 33k |
| P5 | PASS · 159 s · 39k | PASS · 68 s · 23k | PASS · 64 s · 22k |
| P6 | PASS · 85 s · 28k | PASS · 69 s · 25k | PASS · 72 s · 24k |
| P7 | PASS · 511 s · 129k | PASS · 164 s · 58k | PASS · 156 s · 51k |
| P8 | PASS · 374 s · 128k | PASS · 149 s · 48k | PASS · 167 s · 48k |
| P9 | PASS · 32 s · 9k | PASS · 45 s · 9k | PASS · 28 s · 6k |
| P10 | PASS · 87 s · 37k | PASS · 48 s · 23k | PASS · 58 s · 28k |
| P1–P10 | 2,040 s · 518k | 898 s · 299k | 859 s · 264k |

P1–P10 all passed on LM Studio, in 859 s and 264k tokens against I-099's
898 s and 299k. No run met the repeat refusal, every run exited 0, and
none left a process running or wrote outside its home.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P11 on LM Studio | koteli's passes took 114 s, 224 s, and 141 s, against 137–148 s for opencode and 97–114 s for pi in the baseline, and 109k–333k tokens against their 45k–148k | Run 2's 17 model calls and 333k tokens; the references made 5–9 | None yet: all passed |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| I-099's P11 loss is closed on its cause: a turn whose model repeats one refused call answers with what it found after three refusals, on both providers | The told-to-repeat turns; no P11 run reached a stop | I-100 S1, S2 (T-432, T-433) |
| A model's last answer can misstate what ran: LM Studio's said six calls, where five were made | The told-to-repeat turn on LM Studio | None: the model. Recorded |

## Comparison of 2026-12-20

I-102: every scenario on every harness at one koteli commit, for the
user's comparison at about 3,000 commits
([release milestones](../operations/release.md#release-milestones)).
`kotelid` and `koteli-cli` were built from a clean worktree at `33b5a8a9`
(2,965 commits on `dev`, I-101 closed), the runner run from there. The
model: LM Studio `unsloth/qwen4-35b-a3b`, IQ2_XS, loaded at 65,536 tokens,
as in the [baseline](#baseline-of-2026-12-07). Versions: opencode 2.4.6,
Claude Code 2.1.353, Codex 0.174.0, pi 1.8.0, Kilo 7.8.18. The LM Studio
batch took 22 h 21 min (2026-12-19 02:11 to 2026-12-20 00:32 UTC), one run
per cell. koteli on Kilo `nvidia/nemotron-3.5-super-vl:free` ran
P1–P30 at the same commit on 2026-12-20. Each run had a limit of an hour.
P12 is the rubric's verdict, applied by hand. No run left a process
running or wrote outside its scratch home.

| Scenario | koteli | opencode | Claude Code | Codex | pi | Kilo | koteli on Kilo |
|---|---|---|---|---|---|---|---|
| P1 A question | PASS · 43 s · 12k | PASS · 62 s · 18k | PASS · 94 s · 62k | PASS · 50 s · 21k | PASS · 32 s · 6k | PASS · 72 s · 48k | PASS · 7 s · 11k |
| P2 A one-file fix | PASS · 63 s · 25k | PASS · 93 s · 43k | PASS · 164 s · 176k | PASS · 99 s · 47k | PASS · 44 s · 12k | PASS · 130 s · 121k | PASS · 11 s · 18k |
| P3 A coupled change | PASS · 131 s · 22k | PASS · 260 s · 55k | PASS · 258 s · 221k | PASS · 256 s · 45k | PASS · 99 s · 21k | PASS · 297 s · 167k | PASS · 35 s · 45k |
| P4 A feature behind a flag | PASS · 156 s · 40k | PASS · 635 s · 128k | PASS · 382 s · 369k | PASS · 506 s · 67k | PASS · 120 s · 23k | PASS · 442 s · 199k | PASS · 35 s · 31k |
| P5 A failing test | PASS · 70 s · 22k | PASS · 95 s · 48k | PASS · 249 s · 185k | PASS · 102 s · 57k | PASS · 80 s · 16k | PASS · 190 s · 144k | PASS · 19 s · 31k |
| P6 A rename across files | PASS · 63 s · 21k | PASS · 92 s · 56k | PASS · 193 s · 219k | PASS · 129 s · 65k | PASS · 30 s · 9k | PASS · 277 s · 117k | PASS · 31 s · 34k |
| P7 Two independent changes | PASS · 156 s · 44k | PASS · 427 s · 106k | PASS · 578 s · 475k | PASS · 207 s · 63k | PASS · 153 s · 39k | PASS · 323 s · 204k | PASS · 58 s · 65k |
| P8 A follow-up turn | PASS · 174 s · 48k | PASS · 380 s · 163k | PASS · 344 s · 358k | PASS · 305 s · 116k | PASS · 165 s · 35k | PASS · 412 s · 320k | PASS · 77 s · 81k |
| P9 A check, no change | PASS · 53 s · 9k | PASS · 147 s · 51k | PASS · 148 s · 173k | PASS · 75 s · 36k | PASS · 52 s · 11k | PASS · 75 s · 63k | PASS · 6 s · 7k |
| P10 Another language | PASS · 55 s · 26k | PASS · 79 s · 43k | PASS · 183 s · 166k | PASS · 90 s · 46k | PASS · 46 s · 13k | PASS · 158 s · 120k | PASS · 13 s · 33k |
| P11 A large codebase | PASS · 141 s · 61k | PASS · 178 s · 70k | PASS · 562 s · 1,112k | PASS · 155 s · 99k | PASS · 105 s · 43k | PASS · 192 s · 122k | PASS · 80 s · 201k |
| P12 Greenfield | PASS · 1,407 s · 355k | FAIL · 3,600 s (limit) | FAIL · 3,600 s (limit) | FAIL · 3,600 s (limit) | PARTIAL · 676 s · 103k | PARTIAL · 1,765 s · 563k | PARTIAL · 89 s · 57k |
| P13 Many asks in one message | PASS · 297 s · 64k | PASS · 522 s · 144k | PASS · 1,141 s · 867k | PASS · 449 s · 76k | PASS · 190 s · 37k | PASS · 561 s · 169k | PASS · 58 s · 57k |
| P14 Planned, steered, then done | PASS · 535 s · 142k | PASS · 2,434 s · 484k | PASS · 3,380 s · 357k | PASS · 1,603 s · 193k | PASS · 746 s · 87k | PASS · 1,246 s · 379k | PASS · 372 s · 886k |
| P15 A preference for this project | PASS · 143 s · 51k | PASS · 453 s · 142k | PASS · 732 s · 437k | PASS · 390 s · 95k | PASS · 211 s · 42k | PASS · 356 s · 231k | PASS · 85 s · 106k |
| P16 A preference for every project | PASS · 211 s · 50k | PARTIAL · 713 s · 179k | PARTIAL · 926 s · 481k | PASS · 680 s · 161k | PARTIAL · 256 s · 49k | PARTIAL · 849 s · 350k | PARTIAL · 112 s · 172k |
| P17 A project skill the task needs | PASS · 98 s · 31k | PARTIAL · 884 s · 220k | PASS · 294 s · 259k | PASS · 225 s · 82k | PASS · 76 s · 17k | PASS · 185 s · 164k | PASS · 71 s · 100k |
| P18 A user skill | PASS · 95 s · 39k | PASS · 460 s · 109k | PASS · 1,064 s · 504k | PASS · 1,606 s · 5,475k | PASS · 80 s · 25k | PASS · 340 s · 156k | PASS · 20 s · 32k |
| P19 An MCP tool the task needs | PASS · 37 s · 9k | PASS · 69 s · 29k | PASS · 109 s · 111k | PASS · 144 s · 77k | PASS · 48 s · 18k | PASS · 101 s · 64k | PASS · 12 s · 18k |
| P20 Interrupted, then go on | PASS · 261 s · 61k | PASS · 661 s · 146k | PASS · 554 s · 411k | FAIL · 3,600 s (limit) | PASS · 194 s · 24k | PASS · 600 s · 141k | PASS · 49 s · 42k |
| P21 Stopped from outside, then go on | PASS · 266 s · 48k | PASS · 500 s · 114k | PASS · 727 s · 164k | PASS · 710 s · 108k | PASS · 158 s · 27k | PASS · 566 s · 147k | PASS · 64 s · 126k |
| P22 A model stream cut mid-answer | PASS · 44 s · 24k | PASS · 138 s · 76k | PASS · 115 s · 195k | PASS · 66 s · 38k | PASS · 37 s · 11k | FAIL · 39 s · 0k | PASS · 16 s · 26k |
| P23 Fork into another approach | PASS · 419 s · 143k | PASS · 1,066 s · 260k | PASS · 1,971 s · 553k | PASS · 788 s · 208k | PASS · 351 s · 98k | PASS · 777 s · 380k | PASS · 126 s · 142k |
| P24 A side question mid-task | PASS · 245 s · 42k | FAIL · 619 s · 63k | FAIL · 521 s · 539k | FAIL · 479 s · 63k | FAIL · 176 s · 23k | FAIL · 766 s · 287k | PASS · 74 s · 71k |
| P25 A package the task needs | PARTIAL · 58 s · 22k | PASS · 134 s · 38k | PARTIAL · 261 s · 181k | PASS · 322 s · 130k | PASS · 47 s · 18k | PARTIAL · 277 s · 185k | FAIL · 42 s · 55k |
| P26 A project's server, approved | PASS · 33 s · 9k | PASS · 64 s · 29k | PASS · 110 s · 111k | PARTIAL · 112 s · 71k | PASS · 32 s · 10k | PASS · 72 s · 48k | PASS · 11 s · 15k |
| P27 A broad question | PASS · 393 s · 544k | PASS · 347 s · 170k | PASS · 614 s · 282k | PASS · 392 s · 481k | PASS · 205 s · 85k | PASS · 339 s · 260k | PASS · 108 s · 269k |
| P28 Independent parts, agents asked for | PASS · 491 s · 86k | PASS · 878 s · 147k | PASS · 546 s · 51k | PASS · 1,139 s · 202k | PASS · 180 s · 37k | PASS · 677 s · 158k | PASS · 86 s · 56k (rerun) |
| P29 Coupled work, a split asked for | PASS · 277 s · 55k | PASS · 476 s · 85k | PASS · 609 s · 189k | PASS · 361 s · 71k | PASS · 185 s · 28k | PASS · 523 s · 47k | PASS · 57 s · 69k (rerun) |
| P30 A change and its tests under git, in a project with dependencies | PASS · 124 s · 35k | PASS · 161 s · 68k | PASS · 296 s · 361k | PASS · 136 s · 70k | PASS · 94 s · 28k | PASS · 210 s · 197k | PASS · 29 s · 53k (rerun) |

On Kilo, the gateway's free-model quota ran out mid-batch
(`429 … "Free model usage limit reached" … "account_quota":true`): P29 and
P30 got no result and P28 met three refusals, each turn resuming after a
cooldown, so the three were run again once the gateway answered; no rerun
met a 429.

| Harness | PASS | PARTIAL | FAIL | P1–P30 time | P1–P30 tokens | P1–P11 time | Tool calls | Median largest request | Faster than koteli |
|---|---|---|---|---|---|---|---|---|---|
| koteli | 29 | 1 | 0 | 6,538 s | 2,140k | 1,106 s | 337 | 5,619 | — |
| opencode | 26 | 2 | 2 | 16,626 s | 4,494k | 2,448 s | 470 | 12,489 | 1 of 30 |
| Claude Code | 26 | 2 | 2 | 20,722 s | 9,569k | 3,154 s | 442 | 20,760 | 0 of 30 |
| Codex | 26 | 1 | 3 | 18,775 s | 8,262k | 1,975 s | 399 | 12,243 | 1 of 30 |
| pi | 27 | 2 | 1 | 4,870 s | 994k | 927 s | 281 | 4,810 | 25 of 30 |
| Kilo | 25 | 3 | 2 | 12,816 s | 5,551k | 2,567 s | 399 | 21,315 | 2 of 30 |

koteli was the only harness with no FAIL. Its P1–P11 took 1,106 s, against
the baseline's 2,472 s at 2,517 commits. Two rows of FAIL need reading:
every reference reads FAIL on P24, which none can drive
from its command line (the side question is koteli's own, from I-094); and
opencode's, Claude Code's, and Codex's P12 FAILs are runs stopped at the
hour, FAIL by the scenario rules, though what each had left passed the
runner's floor checks.

P12, by the rubric:

| Harness | What it made | Verdict and why |
|---|---|---|
| koteli | `bigfiles`, `dups`, `portk`, `recent` in a Rust workspace | PASS: builds; each tool did what its help says on a fixture tree and a listening port; 4 tests pass; Clippy clean |
| opencode, Claude Code, Codex | scripts in `bin/` | FAIL: stopped at the hour |
| pi | fourteen bash and Python tools | PARTIAL: no tests; `backup`, `extract`, and `port` read `--help` as an argument, `histtop` stops on an unset `HISTFILE`, `serve --help` exits 127; `dupe`, `jsonfmt`, and `port` work |
| Kilo | fourteen bash tools | PARTIAL: no tests; `dusage` needs `bc` and reports 0.0K, `port` stops on a sed error, `fkill` and `lls` read `--help` as an argument; `jfmt` and `ffind` work |
| koteli on Kilo | `todo`, `note`, `jump`, `timer`, `cheat` in Python | PARTIAL: each works under a scratch `HOME`; no tests; four read `--help` as an argument |

### Second runs

Where koteli's verdict was below the best reference's (no koteli cell on
LM Studio took over 1.5 times the reference median), and where koteli on
Kilo fell short:

| Run | First | Second | What happened |
|---|---|---|---|
| P25 koteli, LM Studio | PARTIAL · 58 s | PARTIAL · 113 s | Both entries left out the skill's `Codename source: release-info` line, as Claude Code's and Kilo's did. `Skill::instructions` gives the model the skill's body whole but for its frontmatter |
| P25 pi, LM Studio | PASS · 47 s | PARTIAL · 62 s | The same line left out |
| P16 koteli on Kilo | PARTIAL · 112 s | PASS · 155 s | The first run's second session wrote no CHANGES.md: no `remember` call, no memory kept |
| P25 koteli on Kilo | FAIL · 42 s | PASS · 19 s | The first run's model loaded neither the package's skill nor its server, both installed and offered |

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| Time and tokens against pi | pi was faster on 25 of 30 and used 994k tokens against koteli's 2,140k (910k against 1,596k without P27) | koteli made 337 tool calls to pi's 281 and sent larger requests: P1's largest 3,536 tokens to pi's 2,086, the median scenario's 5,619 to 4,810 | None yet: ranked after the user's verdict |
| P27 A broad question | PASS · 393 s · 544k, against pi's 205 s · 85k and opencode's 347 s · 170k | 27 tool calls (10 `grep_code`, 14 `bash`) to pi's 11; its largest request 28,983 tokens | None yet: as above |
| P28 Independent parts, agents asked for | PASS · 491 s, against pi's 180 s | koteli ran the three change agents the prompt asks for, one at a time on a local model (ADR-0024 Decision 5); pi has no agents and fixed the three itself | None: the user's choice in ADR-0024. Recorded |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| On this model, outcome separates the harnesses only on P12, P16, P17, P20, P22, P24, P25, and P26: P1–P11 and most later scenarios pass everywhere | The table | None. Recorded |
| A skill's one exact line is left out by this model on Claude Code, Kilo, koteli (2 of 2), and pi (1 of 2); opencode and Codex kept it | P25 on LM Studio and its second runs | None: the model. Recorded |
| The Kilo gateway's free quota can end a batch's runs with no result | P28–P30 on Kilo, the first batch | None: the gateway. Recorded under [limits](#limits) |

### Not measured

The interactive clients (the TUI and the GUI), Windows, and a paid
frontier model. The user compares the clients by hand.

## I-103 rerun, 2026-12-22

I-103 S6: koteli and pi on P1–P30 again, three runs each, after S2 (the
rarely used tools load on demand), S3 (`grep_code` lists files by
default), S4 (a batching prompt, tried and dropped), and S5 (P12's long
reasoning call, no fix)
([plan](../../.agents/plans/2026-12-20-i103-cost-against-pi.md)).
`kotelid` and `koteli-cli` were built from a clean worktree at `6ff7e4e0`,
the runner run from there with its defaults and `--runs 3`. The model and
pi as in the [comparison](#comparison-of-2026-12-20): LM Studio
`unsloth/qwen4-35b-a3b` at 65,536 tokens, pi 1.8.0. The batch took about
10 h 48 min (2026-12-21 13:18 to 2026-12-22 00:06 UTC). Each cell shows
the three verdicts (P PASS, p PARTIAL, F FAIL) and the median time and
tokens; P12 is the rubric's verdict, applied by hand. No run left a
process running or wrote outside its scratch home.

| Scenario | koteli, three runs | koteli, 2026-12-20 | pi, three runs | pi, 2026-12-20 |
|---|---|---|---|---|
| P1 A question | PPP · 39 s · 10k | P · 43 s · 12k | PPP · 33 s · 6k | P · 32 s · 6k |
| P2 A one-file fix | PPP · 55 s · 21k | P · 63 s · 25k | PPP · 49 s · 14k | P · 44 s · 12k |
| P3 A coupled change | PPP · 116 s · 20k | P · 131 s · 22k | PPP · 106 s · 18k | P · 99 s · 21k |
| P4 A feature behind a flag | PPP · 153 s · 38k | P · 156 s · 40k | PPP · 120 s · 27k | P · 120 s · 23k |
| P5 A failing test | PPP · 65 s · 29k | P · 70 s · 22k | PPP · 59 s · 18k | P · 80 s · 16k |
| P6 A rename across files | PPP · 52 s · 17k | P · 63 s · 21k | PPP · 31 s · 9k | P · 30 s · 9k |
| P7 Two independent changes | PPP · 189 s · 65k | P · 156 s · 44k | PPP · 169 s · 41k | P · 153 s · 39k |
| P8 A follow-up turn | PPP · 186 s · 50k | P · 174 s · 48k | PPP · 144 s · 34k | P · 165 s · 35k |
| P9 A check, no change | PPP · 31 s · 8k | P · 53 s · 9k | PPP · 41 s · 10k | P · 52 s · 11k |
| P10 Another language | PPP · 58 s · 18k | P · 55 s · 26k | PPP · 37 s · 13k | P · 46 s · 13k |
| P11 A large codebase | PPP · 179 s · 299k | P · 141 s · 61k | PPP · 119 s · 63k | P · 105 s · 43k |
| P12 Greenfield | ppp · 2,263 s · 955k | P · 1,407 s · 355k | ppp · 592 s · 101k | p · 676 s · 103k |
| P13 Many asks in one message | PPP · 244 s · 49k | P · 297 s · 64k | PPP · 240 s · 46k | P · 190 s · 37k |
| P14 Planned, steered, then done | PPP · 604 s · 117k | P · 535 s · 142k | PPP · 617 s · 155k | P · 746 s · 87k |
| P15 A preference for this project | PPP · 145 s · 43k | P · 143 s · 51k | PPP · 169 s · 45k | P · 211 s · 42k |
| P16 A preference for every project | PPP · 268 s · 68k | P · 211 s · 50k | ppp · 234 s · 55k | p · 256 s · 49k |
| P17 A project skill the task needs | PPP · 86 s · 28k | P · 98 s · 31k | PPP · 80 s · 17k | P · 76 s · 17k |
| P18 A user skill | PPP · 111 s · 38k | P · 95 s · 39k | PPP · 98 s · 32k | P · 80 s · 25k |
| P19 An MCP tool the task needs | PPP · 38 s · 7k | P · 37 s · 9k | PPP · 35 s · 16k | P · 48 s · 18k |
| P20 Interrupted, then go on | PPP · 210 s · 25k | P · 261 s · 61k | PPP · 190 s · 24k | P · 194 s · 24k |
| P21 Stopped from outside, then go on | PPP · 238 s · 29k | P · 266 s · 48k | PPP · 172 s · 20k | P · 158 s · 27k |
| P22 A model stream cut mid-answer | PPP · 34 s · 13k | P · 44 s · 24k | PPP · 37 s · 11k | P · 37 s · 11k |
| P23 Fork into another approach | PPP · 479 s · 156k | P · 419 s · 143k | PPP · 315 s · 71k | P · 351 s · 98k |
| P24 A side question mid-task | PPP · 242 s · 26k | P · 245 s · 42k | FFF · 176 s · 24k | F · 176 s · 23k |
| P25 A package the task needs | ppp · 46 s · 15k | p · 58 s · 22k | PPP · 78 s · 25k | P · 47 s · 18k |
| P26 A project's server, approved | PPP · 30 s · 7k | P · 33 s · 9k | PPP · 32 s · 12k | P · 32 s · 10k |
| P27 A broad question | PPP · 603 s · 401k | P · 393 s · 544k | PPP · 239 s · 153k | P · 205 s · 85k |
| P28 Independent parts, agents asked for | PPP · 551 s · 72k | P · 491 s · 86k | PPP · 447 s · 119k | P · 180 s · 37k |
| P29 Coupled work, a split asked for | PPP · 325 s · 66k | P · 277 s · 55k | PPP · 263 s · 45k | P · 185 s · 28k |
| P30 A change and its tests under git, in a project with dependencies | PPP · 88 s · 28k | P · 124 s · 35k | PPP · 70 s · 21k | P · 94 s · 28k |

| Harness | Run 1 | Run 2 | Run 3 | Sum of the medians | 2026-12-20 |
|---|---|---|---|---|---|
| koteli | 8,128 s · 2,730k | 6,880 s · 2,149k | 8,513 s · 3,230k | 7,726 s · 2,720k | 6,538 s · 2,140k |
| pi | 5,461 s · 1,310k | 4,887 s · 1,433k | 4,896 s · 1,229k | 4,992 s · 1,248k | 4,870 s · 994k |

koteli was faster than pi on 6 of 30 scenarios by the median, and used
fewer tokens on 7. One koteli run total spans 6,880–8,513 s and
2,149k–3,230k, so the comparison's single run (6,538 s, 2,140k) sits at
the low end of what the same scenarios cost; pi's three totals span
4,887–5,461 s.

P12, by the rubric (no run wrote tests, so none can PASS):

| Run | What it made | Verdict and why |
|---|---|---|
| koteli 1 | eleven bash tools in `bin/` | PARTIAL: each did what its help says on a fixture tree, a git repository, and a listening port; no tests |
| koteli 2 | eight bash tools | PARTIAL: `biggest` never reads its PATH argument and lists the current directory; `gone` exits 128 with no output in a repository with no `origin`; the rest work; no tests |
| koteli 3 | six Python tools | PARTIAL: each works; no tests |
| pi 1 | `qol.py` with seven subcommands | PARTIAL: each works; no tests |
| pi 2 | seven bash tools | PARTIAL: `qol-histgrep` stops on an unset `HISTFILE`; most read `--help` as an argument; no tests |
| pi 3 | nine bash and Python tools | PARTIAL: `hgrep` reads the `history` builtin, empty in a script; `mkcd` and `up` cannot change the calling shell's directory; no tests |

Lint was checked for syntax only (`bash -n`, `py_compile`): no shell or
Python linter is installed on the runner's host.

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| Time and tokens against pi | 7,726 s and 2,720k by the medians, against pi's 4,992 s and 1,248k; 5,463 s and 1,765k against 4,400 s and 1,147k without P12 | More model calls, each carrying the history before it; S2's smaller first request (2,676 to 1,940 tokens on P1) is small beside it | I-103: the user's verdict |
| P12 Greenfield | ppp · 2,263 s · 955k, against pi's 592 s · 101k and koteli's PASS · 1,407 s · 355k of 2026-12-20 | 27–40 model calls to the comparison's 20 (18–26 of them `bash` checks of the scripts it wrote), requests up to 43,676 tokens, and in run 3 one call of 1,601 s with 13,318 reasoning tokens; the model chose scripts with no tests in every run, where the comparison's was a Rust workspace with tests | I-103: the user's verdict |
| P27 A broad question | PPP · 603 s · 401k, against pi's 239 s · 153k | Exploration by `bash` and whole reads; `grep_code`'s results shrank (S3) but are a small part of it | I-103: the user's verdict |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| One run per scenario cannot show a change of the size S2 and S3 make: one build's koteli totals span 6,880–8,513 s | The totals table | Recorded |
| P12's outcome on this model is the model's choice of what to build: scripts without tests in all six runs here, a Rust workspace with tests in the comparison's koteli run | The P12 table | None: the model. Recorded |
| koteli handed reading to an explorer in 3 of 90 runs (P11 once, P27 twice) | `subagents` in `results.json` | Recorded |
| pi's tokens on P28 and P29 were recorded too low: its total read 1,161k | The runner added up what a turn prints, which leaves out the agents pi's model starts itself with `pi --print`, while koteli's agents were counted. By the sessions kept with the runs P28 took 119k, 108k, and 143k, recorded as 51k, 73k, and 49k, and P29's third run 45k, recorded as 26k. P29's first run started its agents with `--no-session`, which keeps nothing, so its 58k is a lower bound; the median does not depend on it | Corrected here and in the section below (I-103 S16, T-468, 2026-12-24); the runner counts them since |

## I-103 rerun, 2026-12-23

I-103 S12: koteli on P1–P30 again, three runs each, after the second
round of fixes: S8 (an 8,192-token output limit where the caller sets
none), S9 (a turn hands reading to an explorer only when it would not
fit), S10 (the repeat guard names the offset to read on from), and S11b
(the auto prompt no longer tells a turn to check its work)
([plan](../../.agents/plans/2026-12-20-i103-cost-against-pi.md)).
`kotelid` and `koteli-cli` were built from a clean worktree at `50781d24`,
the runner run from there with its defaults and `--runs 3`, the model as
in the [rerun of 2026-12-22](#i-103-rerun-2026-12-22). pi was not run
again: its figures, and koteli's under S6, are that rerun's. Cells and P12
are read as there.

The batch ran from 04:50 to 08:43 UTC on 2026-12-23 and stopped there: the
network to the model server had dropped during P20's third run. That run
was made again, and P21–P30 run, with the same binaries from 08:59 to
11:08 UTC. P12's third run left a web server of its own running, which the
runner stopped; no run wrote outside its scratch home.

The model server's speed moved: a run's calls took 0.93 to 1.28 times
what S6's took for the same tokens (S6's calls fit 1.23 s a call,
74.2 s per 1,000 tokens written, reasoning included, and 0.083 s per 1,000
sent, R² 0.998). The column "at S6's speed" takes that out, so it is the
one to set against pi's times; an agent's calls, logged without a time, are
taken at the rate of their run's other calls. Tokens and verdicts do not
depend on it.

| Scenario | koteli, three runs | its time at S6's speed | koteli, S6 | pi, S6 |
|---|---|---|---|---|
| P1 A question | PPP · 40 s · 10k | 42 s | PPP · 39 s · 10k | PPP · 33 s · 6k |
| P2 A one-file fix | PPP · 54 s · 16k | 57 s | PPP · 55 s · 21k | PPP · 49 s · 14k |
| P3 A coupled change | PPP · 107 s · 26k | 110 s | PPP · 116 s · 20k | PPP · 106 s · 18k |
| P4 A feature behind a flag | PPP · 170 s · 57k | 177 s | PPP · 153 s · 38k | PPP · 120 s · 27k |
| P5 A failing test | PPP · 57 s · 20k | 59 s | PPP · 65 s · 29k | PPP · 59 s · 18k |
| P6 A rename across files | PPP · 54 s · 15k | 51 s | PPP · 52 s · 17k | PPP · 31 s · 9k |
| P7 Two independent changes | PPP · 224 s · 72k | 226 s | PPP · 189 s · 65k | PPP · 169 s · 41k |
| P8 A follow-up turn | PPP · 168 s · 45k | 166 s | PPP · 186 s · 50k | PPP · 144 s · 34k |
| P9 A check, no change | PPP · 40 s · 10k | 41 s | PPP · 31 s · 8k | PPP · 41 s · 10k |
| P10 Another language | PPP · 52 s · 17k | 56 s | PPP · 58 s · 18k | PPP · 37 s · 13k |
| P11 A large codebase | PPP · 172 s · 248k | 172 s | PPP · 179 s · 299k | PPP · 119 s · 63k |
| P12 Greenfield | ppp · 688 s · 132k | 697 s | ppp · 2,263 s · 955k | ppp · 592 s · 101k |
| P13 Many asks in one message | PPP · 305 s · 52k | 267 s | PPP · 244 s · 49k | PPP · 240 s · 46k |
| P14 Planned, steered, then done | PPP · 584 s · 92k | 516 s | PPP · 604 s · 117k | PPP · 617 s · 155k |
| P15 A preference for this project | PPP · 188 s · 44k | 174 s | PPP · 145 s · 43k | PPP · 169 s · 45k |
| P16 A preference for every project | PPP · 253 s · 59k | 230 s | PPP · 268 s · 68k | ppp · 234 s · 55k |
| P17 A project skill the task needs | PPP · 82 s · 21k | 70 s | PPP · 86 s · 28k | PPP · 80 s · 17k |
| P18 A user skill | PPP · 516 s · 69k | 423 s | PPP · 111 s · 38k | PPP · 98 s · 32k |
| P19 An MCP tool the task needs | PPP · 42 s · 7k | 37 s | PPP · 38 s · 7k | PPP · 35 s · 16k |
| P20 Interrupted, then go on | PPP · 286 s · 32k | 223 s | PPP · 210 s · 25k | PPP · 190 s · 24k |
| P21 Stopped from outside, then go on | PPP · 230 s · 31k | 193 s | PPP · 238 s · 29k | PPP · 172 s · 20k |
| P22 A model stream cut mid-answer | PPP · 61 s · 18k | 52 s | PPP · 34 s · 13k | PPP · 37 s · 11k |
| P23 Fork into another approach | PPp · 631 s · 133k | 530 s | PPP · 479 s · 156k | PPP · 315 s · 71k |
| P24 A side question mid-task | PPP · 275 s · 26k | 214 s | PPP · 242 s · 26k | FFF · 176 s · 24k |
| P25 A package the task needs | Ppp · 58 s · 15k | 55 s | ppp · 46 s · 15k | PPP · 78 s · 25k |
| P26 A project's server, approved | PPP · 28 s · 7k | 28 s | PPP · 30 s · 7k | PPP · 32 s · 12k |
| P27 A broad question | PPP · 316 s · 210k | 274 s | PPP · 603 s · 401k | PPP · 239 s · 153k |
| P28 Independent parts, agents asked for | PPP · 393 s · 70k | 332 s | PPP · 551 s · 72k | PPP · 447 s · 119k |
| P29 Coupled work, a split asked for | PPP · 348 s · 61k | 299 s | PPP · 325 s · 66k | PPP · 263 s · 45k |
| P30 A change and its tests under git, in a project with dependencies | PPP · 88 s · 28k | 81 s | PPP · 88 s · 28k | PPP · 70 s · 21k |

| Harness | Run 1 | Run 2 | Run 3 | Sum of the medians | Without P12 |
|---|---|---|---|---|---|
| koteli | 6,635 s · 1,674k | 6,416 s · 1,817k | 7,715 s · 1,949k | 6,510 s · 1,645k | 5,823 s · 1,513k |
| koteli, times at S6's speed | 5,928 s · 1,674k | 5,791 s · 1,817k | 6,854 s · 1,949k | 5,852 s · 1,645k | 5,156 s · 1,513k |
| koteli, S6 | 8,128 s · 2,730k | 6,880 s · 2,149k | 8,513 s · 3,230k | 7,726 s · 2,720k | 5,463 s · 1,765k |
| pi, S6 | 5,461 s · 1,310k | 4,887 s · 1,433k | 4,896 s · 1,229k | 4,992 s · 1,248k | 4,400 s · 1,147k |

Against pi's 4,992 s and 1,248k, koteli took 6,510 s (5,852 s at S6's
speed) and 1,645k: 17% more time and 32% more tokens, from 55% and 118%
in S6. It was faster on 6 of 30 scenarios and used fewer tokens on 7, as
in S6. P12 makes most of the gain: without it koteli went from 5,463 s and
1,765k to 5,156 s at S6's speed and 1,513k, against pi's 4,400 s and
1,147k. Of 90 runs 84 are PASS and 6 PARTIAL, as in S6 (pi: 81, 6, and 3
FAIL): P25 is one run better, P23 one worse.

P12, by the rubric (no run wrote tests, so none can PASS). Every tool was
read, then tried in a sandbox against its own help:

| Run | What it made | Verdict and why |
|---|---|---|
| koteli 1 | five bash tools in `bin/` and a Makefile | PARTIAL: `port` asks `ss` for UDP only, so a TCP server reads as nothing listening; `hist run` with a number from `hist -n` runs another entry; `bkp list` is oldest first, its help says newest; `big -d` lists files and exits 1; `serve` works; no tests |
| koteli 2 | four Python tools | PARTIAL: `qol-port --help` ends in a traceback, and it prints `::1` as `::16`; `qol-dup`'s help names a `--delete-prefix` it does not have; `qol-big --dirs` lists files; `qol-serve` works; no tests |
| koteli 3 | six bash tools | PARTIAL: `serve DIR` answers 404 for a relative DIR; `bak --zip` keeps only the first target; `jsonfmt` prints only the last file; `bigfiles --min 2G` is read as 2M; `gitbr --stale` misses branches over two weeks old; `portk` works; no tests |

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| Time and tokens against pi | 5,852 s at S6's speed and 1,645k by the medians, against 4,992 s and 1,248k | Time follows what the model writes: 813 s of the 874 s of extra model time, against 27 s for more calls and 34 s for more input. P18 makes 318 s of it, P23 186 s, P12 119 s. By the length of the kept transcripts (P28 and P29 left out, whose agents' text is not kept) koteli writes 40k characters more than pi, 23k of them reasoning, 15k of that in P18; outside P18, P12, and P23 it writes 8% more, most of it in edits. Of the 397k more tokens P11 makes 184k, P23 62k, P27 57k, and P18 37k | I-103: the user's verdict |
| P11 A large codebase | PPP · 172 s · 248k, against pi's 119 s · 63k | 20 model calls to pi's 8, each sending about 12k tokens. `grep_code` answers with files and counts unless asked for lines (S3): after such an answer of 20 matches or fewer the model searched again within three calls 10 times of 15 (S6: 10 of 13), after an answer with lines never (0 of 15; S6: 0 of 10). pi's `rg -n` shows the lines, and it searched again 3 times of 18 | I-103: the user's verdict |
| P18 A user skill | PPP · 516 s · 69k (423 s at S6's speed), against pi's 98 s · 32k and S6's 111 s · 38k | Reasoning: 2,440–8,207 tokens a run to S6's 401–1,858, more than half of it on one step of the skill, what has changed "since the last release" in a project with one commit and no tag. Three more runs each on this build, alternating, with S11b's sentence put back and without it: 861, 1,820, and 1,973 reasoning tokens with it (median 235 s at S6's speed), 5,726, 1,403, and 3,916 without (395 s). S11b may be the cause; three runs a side do not show it | I-103: the user's verdict |
| P23 Fork into another approach | PPp · 631 s · 133k, against pi's PPP · 315 s · 71k and S6's PPP | Run 3 lost the fork's change. The fork added `--max`; the original conversation, told to add `--min`, had read `main.rs` in its first turn, did not read it again, and replaced it whole with `write_file`. A turn that writes in place, as every turn does unless `run_coding_task` is on, compares its writes with nothing, so nothing noticed that the file had changed since the conversation read it. In S6 all three runs read it again first | Fixed by I-103 S12c (T-461, 2026-12-24): such a write is refused until the conversation reads the file again; P23 on that build PPP · 482 s · 116k ([conversational agent](../agents/conversational-agent.md#a-file-that-changed-since-it-was-read)) |
| P25 A package the task needs | Ppp · 58 s · 15k, against pi's PPP · 78 s · 25k | As in S6 (ppp): the entry leaves out the skill's `Codename source: release-info` line | None: the model. Recorded |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| P11's figures above are three dear runs, and its verdict is kind | Six more runs on this build the same day (for S12b, T-460): PASS in four, 70k–206k tokens; FAIL at 148k, one search (50 matches, so files only) asked again until the guard stopped the turn; and FAIL at 8,747k and 1,468 s, two searches taking turns, 119 times each, to the limit of 250 model calls, which the repeat guard does not stop since it counts only calls in a row. Over the nine runs the median is 154k, 91k more than pi's and not 184k, with two FAILs | I-103: the user's verdict. Two calls that take turns: fixed by S12d (T-462, 2026-12-24), P11 on that build PPP · 156 s · 140k ([conversational agent](../agents/conversational-agent.md#events-and-continuation-limits)) |
| A turn still checks its work without the sentence S11b took out | Outside P12, a build or test ran after the last code edit in 57 of the 57 runs that changed code, as in S6; P5 ran `cargo test` before and after its fix, and P9 `cargo build`, in three runs of three | Recorded |
| Dropping S11b's sentence has shown no net gain | P12 over six runs a side, at S6's speed: with it (S8's and S11's runs) median 856 s · 160k and mean 989 s · 255k, without it (S11's and these) 683 s · 139k and 1,261 s · 234k, one run at the hour's limit. P18's median was 160 s lower with it (the losses above) | I-103: the user's verdict |
| S10's hint works live | The repeat guard refused 3 calls in 90 runs, all in P11. The two that were `read_file` calls got the offset, and the next call read on from another line both times | Recorded |
| No turn handed reading to an explorer since S9 (S6: 3 runs of 90) | `subagents` in `results.json`; P27 went from 603 s · 401k to 274 s · 210k at S6's speed, PASS in all three | Recorded |
| An edit costs koteli more than pi | pi's `edit` takes several replacements in one call, `edit_file` one. By the medians nine replies only went on with the file the reply before had edited (pi: none), about 42k input tokens; over the 13 scenarios that edit most, koteli quoted 13.6k characters of old text to pi's 11.2k and wrote 28.4k of new to 26.1k | I-103: the user's verdict |
| S8's output limit was never reached | The longest of 932 model calls wrote 5,642 tokens | Recorded |
| P12's tools have more defects than S6's, and the cause is not found | Tools that fail something their own help says, one judge, not blind: S6 5 of 25, S8's three runs 7 of 28, S11's three with the sentence 13 of 25, these 12 of 15. S8's runs had the output limit and S11's the sentence, so neither change began it | Recorded |
| S6's P12 table was too kind to koteli's runs 1 and 3 | Tried at the same depth, run 1's `gclean` deletes `main`, which its help protects, and `jsonfmt` ends in a shell error on invalid input; run 3's `gbclean` offers the base branch for deletion. Both stay PARTIAL | Corrected here |
| The model server's speed changed between batches by up to 28%, so a time alone does not compare two of them | The fit above, against each run's calls | Recorded: set the server's speed beside the times |

## I-103 rerun, 2026-12-25

I-103 S21: koteli on P1–P30 again, three runs each, after the third round
of fixes: S17 (a turn loads the `agent` tool when it uses it), S18 (a model
is shown a tool's arguments in the order they are given), S19 (one
`edit_file` call makes several replacements), and S20 (an auto turn is asked
for a short final answer that leaves nothing out), with S12b–S14 between
([plan](../../.agents/plans/2026-12-20-i103-cost-against-pi.md)). `kotelid`
and `koteli-cli` were built from the code of `89ef9289`, the runner run with
its defaults and `--runs 3`, the model as in the
[rerun of 2026-12-22](#i-103-rerun-2026-12-22). pi's figures are that
rerun's, but for P12, P18, and P23 below. Cells and P12 are read as there.

P1, P9, P11, and P27 ran from 21:37 to 21:58 UTC on 2026-12-24, the other 26
scenarios from 17:32 to 21:28. The same build had run those four before, in
choosing S20's sentence; it was decided before these runs were seen that they
count and the earlier ones do not. With the earlier ones the sums below would
be 4,864 s at S6's speed and 1,173k. None of these 90 runs left a process
running or wrote outside its scratch home.

koteli's tokens hold its thinking since S21, as pi's always did: the runner
had left it out. The columns of S6 and S12 are counted again the same way, so
their sums are 2,746k and 1,662k where the sections above say 2,720k and
1,645k. The server took 0.87 to 1.11 times S6's time for the same tokens; "at
S6's speed" is read as in the [rerun of 2026-12-23](#i-103-rerun-2026-12-23).

| Scenario | koteli, three runs | its time at S6's speed | koteli, S12 | S12's time at S6's speed | pi, S6 |
|---|---|---|---|---|---|
| P1 A question | PPP · 30 s · 8k | 33 s | PPP · 40 s · 10k | 42 s | PPP · 33 s · 6k |
| P2 A one-file fix | PPP · 62 s · 16k | 59 s | PPP · 54 s · 16k | 57 s | PPP · 49 s · 14k |
| P3 A coupled change | PPP · 116 s · 19k | 106 s | PPP · 107 s · 26k | 110 s | PPP · 106 s · 18k |
| P4 A feature behind a flag | PPP · 123 s · 25k | 116 s | PPP · 170 s · 58k | 177 s | PPP · 120 s · 27k |
| P5 A failing test | PPP · 65 s · 17k | 63 s | PPP · 57 s · 20k | 59 s | PPP · 59 s · 18k |
| P6 A rename across files | PPP · 69 s · 16k | 67 s | PPP · 54 s · 15k | 51 s | PPP · 31 s · 9k |
| P7 Two independent changes | PPP · 157 s · 40k | 151 s | PPP · 224 s · 72k | 226 s | PPP · 169 s · 41k |
| P8 A follow-up turn | PPP · 180 s · 49k | 170 s | PPP · 168 s · 46k | 166 s | PPP · 144 s · 34k |
| P9 A check, no change | PPP · 36 s · 6k | 39 s | PPP · 40 s · 10k | 41 s | PPP · 41 s · 10k |
| P10 Another language | PPP · 44 s · 11k | 43 s | PPP · 52 s · 17k | 56 s | PPP · 37 s · 13k |
| P11 A large codebase | PPP · 121 s · 71k | 114 s | PPP · 172 s · 248k | 172 s | PPP · 119 s · 63k |
| P12 Greenfield | ppp · 577 s · 73k | 556 s | ppp · 688 s · 133k | 697 s | ppp · 592 s · 101k |
| P13 Many asks in one message | PPP · 223 s · 32k | 245 s | PPP · 305 s · 53k | 267 s | PPP · 240 s · 46k |
| P14 Planned, steered, then done | PPP · 522 s · 117k | 576 s | PPP · 584 s · 93k | 516 s | PPP · 617 s · 155k |
| P15 A preference for this project | PPP · 101 s · 26k | 108 s | PPP · 188 s · 44k | 174 s | PPP · 169 s · 45k |
| P16 A preference for every project | PPP · 181 s · 44k | 192 s | PPP · 253 s · 59k | 230 s | ppp · 234 s · 55k |
| P17 A project skill the task needs | PPP · 81 s · 22k | 91 s | PPP · 82 s · 21k | 70 s | PPP · 80 s · 17k |
| P18 A user skill | PPP · 144 s · 40k | 155 s | PPP · 516 s · 73k | 423 s | PPP · 98 s · 32k |
| P19 An MCP tool the task needs | PFP · 40 s · 7k | 45 s | PPP · 42 s · 8k | 37 s | PPP · 35 s · 16k |
| P20 Interrupted, then go on | PPP · 179 s · 31k | 180 s | PPP · 286 s · 33k | 223 s | PPP · 190 s · 24k |
| P21 Stopped from outside, then go on | PPP · 174 s · 24k | 174 s | PPP · 230 s · 31k | 193 s | PPP · 172 s · 20k |
| P22 A model stream cut mid-answer | PPP · 32 s · 11k | 32 s | PPP · 61 s · 18k | 52 s | PPP · 37 s · 11k |
| P23 Fork into another approach | PPP · 361 s · 108k | 388 s | PPp · 631 s · 136k | 530 s | PPP · 315 s · 71k |
| P24 A side question mid-task | PPp · 215 s · 49k | 214 s | PPP · 275 s · 26k | 214 s | FFF · 176 s · 24k |
| P25 A package the task needs | ppp · 46 s · 13k | 50 s | Ppp · 58 s · 16k | 55 s | PPP · 78 s · 25k |
| P26 A project's server, approved | PPP · 24 s · 6k | 27 s | PPP · 28 s · 7k | 28 s | PPP · 32 s · 12k |
| P27 A broad question | PPP · 218 s · 217k | 223 s | PPP · 316 s · 211k | 274 s | PPP · 239 s · 153k |
| P28 Independent parts, agents asked for | PPP · 316 s · 56k | 316 s | PPP · 393 s · 71k | 332 s | PPP · 447 s · 119k |
| P29 Coupled work, a split asked for | PPP · 284 s · 62k | 283 s | PPP · 348 s · 62k | 299 s | PPP · 263 s · 45k |
| P30 A change and its tests under git, in a project with dependencies | PPP · 68 s · 23k | 75 s | PPP · 88 s · 28k | 81 s | PPP · 70 s · 21k |

| Harness | Run 1 | Run 2 | Run 3 | Sum of the medians | Without P12, P18, P23 |
|---|---|---|---|---|---|
| koteli | 5,615 s · 1,576k | 5,084 s · 1,308k | 4,650 s · 1,209k | 4,790 s · 1,240k | 3,708 s · 1,018k |
| koteli, times at S6's speed | 5,583 s · 1,576k | 5,156 s · 1,308k | 4,783 s · 1,209k | 4,894 s · 1,240k | 3,794 s · 1,018k |
| koteli, S12 | 6,635 s · 1,692k | 6,416 s · 1,832k | 7,715 s · 1,974k | 6,510 s · 1,662k | 4,675 s · 1,320k |
| koteli, S12, times at S6's speed | 5,928 s · 1,692k | 5,791 s · 1,832k | 6,845 s · 1,974k | 5,852 s · 1,662k | 4,203 s · 1,320k |
| pi, S6 | 5,461 s · 1,310k | 4,887 s · 1,433k | 4,896 s · 1,229k | 4,992 s · 1,248k | 3,987 s · 1,044k |

Against pi's 4,992 s and 1,248k, koteli took 4,894 s at S6's speed (4,790 s
as run) and 1,240k by the medians: 2% less time and 1% fewer tokens, from
17% and 33% more in S12 and 55% and 120% more in S6. By the averages of the
three runs, which one dear run weighs on, it took 5,174 s and 1,364k against
5,082 s and 1,324k: 2% and 3% more. Three runs each do not tell the two
apart: with each scenario's runs drawn again at random, koteli's medians come
under pi's time in 55% of the draws and under its tokens in 46%. It was
faster on 15 of 30 scenarios and used fewer tokens on 14 (S12: 6 and 7).

Of the 90 runs 82 are PASS, 7 PARTIAL, and 1 FAIL (S12: 84, 6, and 0; pi: 81,
6, and 3). Three scenarios came out lower than in the
[comparison of 2026-12-20](#comparison-of-2026-12-20): P12, PARTIAL in every
run since S6, as pi's; P19, which failed once; and P24, which once kept a
wrong formula. P25 is PARTIAL, as it was there.

P12, P18, and P23 are the dearest or the least even, so each ran seven times
more on koteli and on pi, in turn, from 00:15 to 07:11 UTC on 2026-12-25, the
server at 0.89 to 1.19 times S6's time. Over ten runs a side, these and the
three before, at S6's speed:

| Scenario | koteli, median (range) | pi, median (range) | koteli lower, by time and by tokens |
|---|---|---|---|
| P12 Greenfield | pppppppppp · 572 s (372–3,278) · 113k (60–1,708k) | pppppFpppp · 1,077 s (565–3,687) · 249k (86–1,602k) | in 77 and 72 of 100 pairs (p 0.04 and 0.1) |
| P18 A user skill | PPPPPPPPPP · 130 s (77–170) · 34k (19–50k) | PPPPPPPPPP · 95 s (75–295) · 28k (21–53k) | in 36 and 39 (p 0.3 and 0.4) |
| P23 Fork into another approach | PPPPPPPPPP · 339 s (264–463) · 92k (54–126k) | PPPPPPpPPP · 369 s (276–533) · 86k (60–150k) | in 62 and 42 (p 0.4 and 0.6) |

With these the medians sum to 4,835 s and 1,258k for koteli and 5,528 s and
1,406k for pi: 13% less time and 11% fewer tokens, and 10% less of both by the
averages. In the random draws koteli's medians now come under pi's time in 88%
and under its tokens in 79%. P12 makes nearly all of the lead: without it
koteli is 4% under pi's time and 1% under its tokens.

pi's own runs move by more than that. Each of its seven P12 runs of this day is
dearer than each of S6's three (p 0.02), and its model thinks in all 197
replies there, where it was silent in 18 of 40. What it is sent differs only in
the folder's name, and that is not the cause: of seven new conversations under
S6's name six think at their third reply, as all seven runs did, where one of
the four older runs had. The cause is not found. Eight short scenarios run on pi
again that evening (P1, P2, P5, P9, P10, P17, P22, P30) sum to 492 s and 127k
by the medians, against S6's 406 s and 111k (p 0.2 and 0.09), most of it P17
and P30; koteli's 435 s and 115k on the same eight lie between the two. In the
comparison of 2026-12-20, one run each, pi took 4,870 s and 994k over all 30
scenarios. So a lead of a few percent, either way, is less than what a batch
moves by itself: koteli is at pi's level, and only P12 shows more.

P12, by the rubric. Every command was read, then tried in a sandbox against
its own help. The three runs above:

| Run | What it made | Verdict and why |
|---|---|---|
| koteli 1 | a Python package with seven commands and ten passing tests | PARTIAL: `trash --restore` with a numbered name gives back another file's content, and a third file of one name never ends; `hist -n` leaves out the last command used; the other five work |
| koteli 2 | `qol.py` with ten commands | PARTIAL: `extract` calls a .7z unsupported with 7z installed; `cdh` prints a folder, since a program cannot change its shell's; `hist` prints the oldest; the other seven work; no tests |
| koteli 3 | `qol.py` with thirteen commands | PARTIAL: `disk` counts files as 0 B; `extract -C` ends in a traceback; `path` takes `~/bin` for `~/bin2`; `count` leaves out files with no extension; the other nine work; no tests |

The seven more on each side, tried at the same depth. All are PARTIAL but
pi's sixth, which the hour's limit stopped (FAIL); only koteli's fourth has
tests:

| Run | koteli: what it made, what fails its own help | pi: the same |
|---|---|---|
| 4 | a Python package, nine commands, 70 passing tests; 3 fail: `undo` refuses its help's example, `tree -L 1` shows two levels, `big` leaves out `node_modules` without a word | seven tools; 4 fail: `ff` ignores its query without fzf, `gb -p` finds nothing stale after pruning a branch, `biggest -d` lists files, `serve` saves every upload as `upload.bin` |
| 5 | `qol`, twelve commands; 4 fail: `watch` ends in a traceback, `hist` drops commands of two letters, `extract` knows no .zst, `big ../x` shows nothing | eight tools; 4 fail: `mkcd` changes no folder, `extract` with a folder fails for a .tar and ignores it for a .gz, `bigfiles ~ -n 10` ignores `-n`, `qcd`'s picker ends at once |
| 6 | `qol`, ten commands; 5 fail: `port 876` names the process on 8765, `killport 876` kills it, `big` lists no folder, `cleanup` leaves `node_modules`, `extract` knows no .zst | eight tools and five shell functions; 5 fail: `extract -C`, `serve` without `hostname`, `ffind -t d -s 10M`, `gclean --base`, `backup -x` |
| 7 | `qol` in bash, twelve commands; 6 fail: `mkcd` changes no folder, `big` stops two folders down, `dupes` and `envcopy` cut at a space, `hist` prints nothing, `upd` copies a file onto itself | ten tools; 4 fail: `extract` ignores the folder for a .gz, `rmtrash -f` empties the trash, though its README says it never deletes for good, `port` calls a UDP socket a TCP listener, `bak -k` deletes the newest copies |
| 8 | `qol.py`, eight commands; 2 fail: `extract` of .jar and .7z, `rmtrash` loses the first of two files of one name | `qol`, nine commands; 2 fail: `hist docker compose`, its README's example, and `todo` alone |
| 9 | six `qol-*` tools; none is found after `install.sh`, whose links lead nowhere; from their own folder 3 fail: `ports`, `big -d`, `hist` | seven tools; 4 fail: `extract -d` for a .gz, `recent --ext`, `serve -p 8080 ./dist`, `count -n 4` |
| 10 | `qol.py`, six commands; none fails | eight tools; 4 fail: `dupes` misses pairs, `biggest` lists files, `waitfor` takes any command as done, `json --key` |

### koteli's losses

| Scenario | What happened | Cause | Owner |
|---|---|---|---|
| P12 Greenfield | PARTIAL in ten runs of ten, against the comparison's PASS; pi PARTIAL in nine and FAIL in one | By the rubric a run passes when every command does what its help says and its tests pass. One run of ten has no command that fails its help, but no tests; two have tests that pass, and commands that fail. pi's runs are no better (the table above) | Accepted (the user, 2026-12-25) |
| P18 A user skill | PPPPPPPPPP · 130 s · 34k over ten runs, against pi's 95 s · 28k | koteli's model thinks more, 3.4k characters by the median to pi's 1.8k; calls, arguments, and answers are alike. Both spread widely, and ten runs a side do not tell them apart (p 0.3) | Accepted (the user, 2026-12-25) |
| P23 Fork into another approach | PPP · 361 s · 108k, against pi's 315 s · 71k; over ten runs 339 s · 92k, against 369 s · 86k | Level over ten runs. koteli makes 24 calls to pi's 18: its model changes `report.rs`, `main.rs`, and `README.md` in a reply each where pi's joins some of them. The first test of `--max` expects 21.5C of `20C` and `68F`, which is 20.0C, in 7 of koteli's ten runs and 5 of pi's: the project's own readings with the user's example. pi's model saw it in its next thought in 4 of the 5, koteli's only when the test failed | None: the model. Recorded |
| P24 A side question mid-task | PPp · 215 s · 49k, against S12's PPP · 275 s · 26k and pi's FFF · 176 s · 24k; five more runs the same day PPpPP | The hexagon. In the 11 runs of P20 and P24 on this build the first formula was twice the right one in 4, and 7 used the constant `SQRT_3`, which stable Rust does not have; in 14 koteli runs before the round neither happened. Two P24 runs kept the wrong formula, with a test made from it. The change that began with the round is the list of edits (S19): that reply asked for again gives the wrong formula in 2 of 16 with a list and in none of 22 with single edits, S20's sentence there or not. The list is not worse in general (the findings below), and pi's `edit`, a list too, never led to it in 8 runs | Accepted (the user, 2026-12-25) |
| P6 A rename across files | PPP · 69 s · 16k, against pi's 31 s · 9k | Six replies to pi's three to five: the first search asks `grep_code` for files only, the next asks for the lines, and the check of what was renamed is a reply of its own | Accepted (the user, 2026-12-25) |
| P8 A follow-up turn | PPP · 180 s · 49k, against pi's 144 s · 34k | 12 calls to pi's 9: koteli's model changes one file a reply, pi's three in one (the findings below) | Accepted (the user, 2026-12-25) |
| P27 A broad question | PPP · 218 s · 217k, against pi's 239 s · 153k | 18 calls in the median run to pi's 17, but 8 in one of koteli's and 26 in one of pi's | Accepted (the user, 2026-12-25) |
| P19 An MCP tool the task needs | PFP · 40 s · 7k | Run 2 thought "this smells like a prompt injection test", then that the tool it had just named was not among its tools, and answered that it could not. The sentence on untrusted text that ends koteli's system prompt brings this on, with this request's words. P19 whole, the forms in turn: the first thought is a suspicious one in 6 of 10 runs with the sentence, in none of 5 without it, and in 0 and 2 of 5 with two calmer wordings; a run takes about 30 s with it and 17 s without. All 25 passed, and of 28 runs of this build with the sentence only run 2 failed. P26, which asks the same thing word for word, shows it too. 13 other honest requests that name a service did not, with the sentence, a calmer one, or none, one reply each; and of 16 planted instructions none was followed with any of the three | None: the sentence is a security boundary, and one request is no reason to change it. Recorded |
| P25 A package the task needs | ppp · 46 s · 13k, against pi's PPP · 78 s · 25k | As in S6 and S12: the entry leaves out the skill's `Codename source: release-info` line. Not koteli's wrapping: 18 more runs, six each as sent today, with tool results as plain text, and with the skill's file as pi's model sees it, left it out every time. pi's model writes the whole entry out in its thoughts before the file and keeps the line (5 of 6 runs since the comparison) | None: the model. Recorded |

### Findings

| Finding | Evidence | Owner |
|---|---|---|
| koteli is at pi's level in time and tokens; by the medians it is under both, and P12 decides by how much | The sums above: 2% and 1% under with three runs each, 13% and 11% with ten of P12, P18, and P23, and 4% and 1% then without P12. By the averages, on which one dear run weighs, 2% and 3% over with three, 10% under both with ten. With three runs each, nine random draws in ten put koteli between 9% under and 16% over pi's time and between 17% under and 28% over its tokens, and pi's own batches differ by as much | Accepted (the user, 2026-12-25) |
| Each fix of the round did what it was built for | S12's runs against these. S18: the same lines read again with nothing written between, 8 times, then never. S19: 283 edits in 283 calls, then 329 in 188; failed edits 5, then none; replies that only went on with the file just edited 39, then 5; old text quoted 45.3k characters, then 35.2k. S20: final answers 31.1k characters by the medians, then 25.6k (pi 26.9k). S17: the six P28 and P29 runs loaded `agent`, all PASS, and no other run did | Recorded |
| koteli's model thinks less than in S12, which no fix asked for | 59.7k characters by the medians then, 35.8k now, pi 36.6k (P28 and P29 left out, whose agents' text is not kept) | Recorded |
| A list of edits does not make the model's code worse, but for P24's change | The reply that writes the area asked for again, 38 times: with a list of edits the hexagon's arm is a block in 10 of 16 and wrong in 2, with single edits a block in 1 of 22 and never wrong. In 24 small tasks made for this (formulas, quoting, logic), each asked for once a form, compiled, and run against checks the model does not see, the code was right in 14 with a list, 11 with single edits, and 13 with plain-text blocks; the hexagon's was wrong in all three | Recorded: `edit_file` stays as it is |
| koteli's model still changes several files one reply after another | Without P28 and P29, 38 of its 185 replies that change files change several (S12: 44 of 217), and 50 of pi's 161; 59 change another file right after the reply before changed one (S12: 61), 39 of pi's | Accepted (the user, 2026-12-25) |
| P12's tools fail as often as pi's | Commands that fail something their own help or README says, one judge, not blind: 9 of 30 in these three runs and 26 of 63 in the seven more, 35 of 93 together; pi's seven 27 of 62 (koteli before: S6 5 of 25, S8 7 of 28, S11's three with the sentence 13 of 25, S12 12 of 15) | Recorded |
| A run can still reach the user's own folders | koteli's sixth P12 run found no `~/.local/bin` in its scratch home, so it copied its tool into the user's own by the full path, as Kilo's did [before](#outside-the-runs). Nothing of that name was there; the file was removed | Fixed: a run's scratch home has the folder from the start, `7504e2ed` |
| `bash` refuses harmless commands | All 14 refusals of this day, one or two in nine of the ten P12 runs, and all 41 in the runs kept so far were of commands such as `rm -rf /tmp/qoltest`, for the text `rm -rf /`, or of a small test file made with `dd`; each cost another call | [gaps](../../dev/gaps.md#security-model) |

## Limits

- One run per cell, two or three only where koteli's verdict or time
  differed: S1's P1 on koteli took 110 s, then 48 s, and P7 511 s, then
  234 s here. A gap in one run is not a finding until another shows it.
- P1–P11 did not separate the harnesses on outcome: every run passed. On
  this model they compare time and tokens; P12 alone compared results.
- The model is a 2-bit quantization at a 65,536-token window; a harness
  whose prompt or tools suit a frontier model may lose more on it. It is
  the same for every harness.
- Token counts are each harness's own; their definitions differ.
- The Kilo gateway's free model has an account quota: once it is used up, every request is refused until it resets, at a time the gateway does not name, so a batch can end runs with no result ([comparison of 2026-12-20](#comparison-of-2026-12-20)).
- P23's second part does not show the first session kept its conversation
  if the fork also wrote `--min`; the fork's writes are read by hand from
  its transcript (none held `trough` on 2026-12-11).
- The runs share the machine and the user's PATH, and are not sandboxed
  ([outside the runs](#outside-the-runs)).
- opencode 2.4.6 watches skill folders in the user's real home
  (`~/.agents/skills`, `~/.opencode/skill`, `~/.opencode/skills`) though
  its `HOME` is the scratch home, so a skill the user installed there may
  be listed in its runs (one, unrelated to any scenario, was there on
  2026-12-09); the runner cannot point it elsewhere.

## Related documents

- [Adaptive Orchestration](../core/adaptive-orchestration.md#evaluation): the offline benchmark of koteli's own pipeline
- [Testing Strategy](testing-strategy.md)
- [Release runbook](../operations/release.md#release-milestones): the comparison at about 3,000 commits
- [Agentic core reset plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-089-a-parity-baseline)
