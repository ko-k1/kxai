---
title: Project Tasks
last_updated: 2026-12-14
---

# Project Tasks

Task execution and history. Which capability to work on comes from
[`now.md`](now.md), not from this file
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).

- `Active`: only tasks selected for the active Initiative (`pending`,
  `in_progress`, or `blocked`); never `done` or `cancelled`.
- `Backlog`: unselected tasks; a pending task here is not an instruction to
  work on it now.
- `Completed`: `done` tasks, kept as history, newest group first.
- `Cancelled`: cancelled tasks, with a brief reason.

## Active

#### T-431: I-099 S3 — review of the Initiative's whole implementation
- **Status**: 🔄 in_progress | **Priority**: high | **Area**: review of `8694c0fb..feat/i099-s2-live`; fixes only where a finding is verified, each with a test seen failing first
- **Desc**: S3 of [I-099](../.agents/plans/2026-12-16-i099-search-the-whole-project.md): review-change over the diff from before S1 to S2's head (`grep_code` searching the whole project and naming its stops, its `.gitignore` reading, the client summary's count, the deleted infrastructure adapter, the docs). Acceptance: each verified finding fixed with a test seen failing first, or deferred by the user, recorded here; the Initiative then closes on its exit criteria.
- **Findings** (2026-12-17): (1) `grep_code` reads a file whole before checking it against the 1 MiB limit (`WorkingTreeRepository::read_file` is `std::fs::read`; the port has no size): one unnarrowed search over a project holding a 2 GiB file raised peak memory from 17 MiB to 2,068 MiB in 1.9 s (a probe in `chat_tools`, reverted), and the read counts against the 64 MiB budget, so a large file sorting early stops the search before the rest ("No matches; stopped after reading 4 MiB, searched 0 of 2 files, 1 not reached" with a 5 MiB file and a 4 MiB budget). Before I-099 only the first 100 files were read; the fix needs the `Repository` port to tell a file's size: asked of the user. (2) A `!` rule re-included a file under a directory a `.gitignore` excludes, where git (`check-ignore`) and rg keep it ignored (`dist/` then `!dist/keep.js`; `build/` with `!keep.txt` in `build/.gitignore`; `vendor/` with `!*.c` in `vendor/pkg/.gitignore`): fixed in `e5709a6e`, a unit test and the linked test (`!build/out.js`) each seen failing first, 5 sabotages caught. (3) "searched all 1 file, 0 not reached" (S2): fixed in `620b55f0`, its test seen failing first. Checked and sound: the client summary counts only `<path>:<line>:` lines; the fixture's `GREP:` drives the real tool; the changelog claims what ships; no unbounded channel, dropped error, or secret in the diff.

## Completed

#### T-430: I-099 S2 — P11 live on LM Studio and Kilo, P1–P10, the greenfield prompt
- **Status**: ✅ done | **Priority**: high | **Area**: none in code; `docs/quality/parity-baseline.md` (a new section), `dev/gaps.md`, dev and plan records
- **Desc**: S2 of [I-099](../.agents/plans/2026-12-16-i099-search-the-whole-project.md): koteli after S1 and S1b, live. Acceptance: P11 three times on LM Studio `unsloth/qwen4-35b-a3b` (65,536) and on Kilo `nvidia/nemotron-3.5-super-vl:free`, recorded in the parity page with outcome, calls, tokens, time, and any search that stopped at a bound, against the baseline's koteli, opencode, and pi; P1–P10 once on LM Studio against the baseline; the greenfield prompt (P12) on both models by its rubric.
- **Plan** (under the Initiative's approval): (1) Build `kotelid` and `koteli-cli` at S1b's head and copy them out of the target. (2) In parallel, P11 three times on each model (`scripts/parity/run.py --harness koteli`, and `--harness koteli-kilo --no-load`): P11 only reads, so the batches do not contend for the machine. (3) Then, one after another, P1–P10 and P12 on LM Studio, and P12 on Kilo. (4) Read each P11 run's `grep_code` results for the stop lines; judge P12 by hand with its rubric; record all in the parity page and the gaps row.
- **Done** (2026-12-17): recorded in [I-099 live](../docs/quality/parity-baseline.md#i-099-live-2026-12-16), built at `c181cf00`, results under `~/.cache/koteli-runs/2026-12-16-i099-s2-*`. P11 on LM Studio: PASS 652 s · 397k (an explorer's 15 model calls), PASS 189 s · 229k (14), FAIL 946 s · 7.99M (251, the turn limit: its five searches done, the model asked for one whole-file `read_file` 243 times in a row, 241 refused, answer the stop notice alone; I-098 A5 dropped the stop after five failed rounds). P11 on Kilo: PASS 250 s · 198k (12), 50 s · 134k (9), 123 s · 134k (10). No search the sessions kept answered "No matches" over files it had not read; each stop was named ("searched 156 of 938 files, 782 not reached"), and the models narrowed `path_glob` after one. P1–P10 on LM Studio: all PASS, 898 s · 299k against the baseline's 2,040 s · 518k. P12: LM Studio FAIL at the limit (3,566 s of model time; kept a Rust `qol` that builds, 10 tests pass, Clippy clean, `big --dirs` ignoring `--top` and order); Kilo PARTIAL 343 s · 270k (a Python `qol`, no tests, `mark` with no flag a traceback, its own `mark jump` hint refused, `repeat` refusing `-la`). Cleanup: only the user's daemon, `daemon.json` time kept, no model loaded, no Kilo key in any kept file. UNVERIFIED: what LM Studio run 1's explorer's 10 searches said (an agent's tool results are not kept); a Python linter on Kilo's P12 (none installed).

#### T-429: I-099 S1b — `grep_code` skips what `.gitignore` ignores; the unused infrastructure `GrepCode` deleted
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/agents` (`Cargo.toml`, `repository_tools.rs`), `crates/infrastructure` (`tools/grep.rs` deleted, `tools/mod.rs`), `apps/cli/tests/end_to_end/search.rs`, `Cargo.lock`, `docs/agents/conversational-agent.md`, `dev/gaps.md`, `CHANGELOG.md`, dev and plan records
- **Desc**: S1b of [I-099](../.agents/plans/2026-12-16-i099-search-the-whole-project.md), the user's checkpoint decisions after S1 ("yes to both, then start S2"): `grep_code` reads the project's `.gitignore` files through the repository and skips what they ignore, each file's rules under its own directory and a deeper one's first, as ripgrep does, counting what it skipped; the `ignore` crate joins `koteli-agents` (approved); `koteli_infrastructure::tools::GrepCode`, built nowhere, is deleted (approved). Acceptance: unit tests, each seen failing first: a file a root or deeper `.gitignore` ignores is never searched and is counted, a deeper `!` rule re-includes one; linked: a `build/` the project's `.gitignore` ignores holds the pattern and is never named; the workspace builds without the deleted adapter and the gate is green.
- **Done** (2026-12-16): `grep_code` reads the project's `.gitignore` files through the repository and never searches what they ignore, each file's rules under its own directory, a deeper one's first, counting what it skipped (`1 file not searched: ignored by .gitignore.`) and naming a `.gitignore` it could not read (`a7d85a2d`); the `ignore` crate joined `koteli-agents`, a one-line lockfile change; `koteli_infrastructure::tools::GrepCode` deleted (`a1f6de59`); docs (`95894c45`). Seen: 3 unit tests, each failing on a build with its behavior removed (4 sabotages: no filter, the shallow layer first, a layer applied outside its directory, the unread note gone); the linked test printed `command result: 1 match; searched all 1205 files: zz/last.rs:1: const NEEDLE_ONLY_HERE: u8 = 1; 1 file not searched: ignored by .gitignore.` and, with the filter removed, named `build/out.js:1:`. Gate: 12 steps passed (4,020 tests, 0 failed, 20 ignored; 269 script tests). UNVERIFIED: a real model's search in a project whose `.gitignore` hides what the agent policy does not (S2's projects are judged as they come).

#### T-428: I-099 S1 — `grep_code` searches the whole project and names its stops
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/agents` (`repository_tools.rs`, `test_support.rs`, `worker/tests.rs`), `crates/protocol` (`tool_summary.rs`), `apps/cli/tests/end_to_end/` (`fixture_model.rs`, a new `search.rs`, `main.rs`), `docs/agents/conversational-agent.md`, `dev/gaps.md`, `CHANGELOG.md`, dev and plan records
- **Desc**: S1 of [I-099](../.agents/plans/2026-12-16-i099-search-the-whole-project.md): `RepositoryGrepCode`, which every turn, explorer, and worker builds, reads every file its repository lists instead of the first 100 of the sorted listing, stops at `max_results` or a read budget, and says which and what it did not search. Acceptance: on the fixture model, linked: a turn's `grep_code` over a project of 1,200 files finds a match that only the last file of the sorted listing holds, where the 100-file cap does not; unit tests: a search stopped at `max_results` or its read budget names the stop and the files left, no match reads `No matches` over every file the turn may read, hidden paths and generated trees are never read, oversized files are counted; timings on this repository and a 20,000-file fixture recorded; one P11 run on LM Studio.
- **Done** (2026-12-16): `grep_code` reads every file the agent policy lets the turn read, in sorted order, stops at `max_results` (default 30, at most 200) or after reading 64 MiB, and its first line says which, with the files searched and those not reached; a binary file or one over 1 MiB is counted, never matched, five named at most; it yields every 64 files (`6610625c`). Found in S1 and fixed: the TUI's and `koteli-cli chat`'s match count counted the result's first line, so "No matches" read "1 match" (`a6fc7f09`). Seen: 7 new unit tests and 2 migrated, each failing on a build with its behavior removed (9 sabotages: the 100-file cap, the stop line, the clamp, the binary check, every unsearched file named, the yield, the budget), and the summary table failing first on "No matches" ("1 match"); the linked test `search::a_turns_search_reads_the_whole_project_and_no_hidden_path` printed `command result: 1 match; searched all 1204 files: zz/last.rs:1: const NEEDLE_ONLY_HERE: u8 = 1;` and failed with the 100-file cap (`No matches; searched 100 of 1204 files.`) and with `.env` not hidden (`2 matches … .env:1:`). Timings (debug build, a turn's tool stack): this repository's 1,179 files in 0.17 s; 20,000 files of 2 KB in 0.58 s, neither near the budget. P11 on LM Studio `unsloth/qwen4-35b-a3b` (65,536): PASS in 135 s and 140,282 tokens, 11 model calls, 4 `grep_code`, 4 `read_file`, 3 `bash`, largest request 17,917 tokens, against the baseline's koteli PASS in 432 s and 375k (22 calls), then FAIL; its first search answered `30 matches, stopped at max_results, so more may follow; searched 416 of 938 files, 521 not reached.`, its second `No matches; searched 937 of 938 files.`, and its fourth, narrowed to `crates/core/**`, found `crates/core/src/chat.rs:612`. Gate: 12 steps passed (4,017 tests, 0 failed, 20 ignored; 269 script tests). Freed for the build, with the user's approval: three merged worktrees' `target/` (`feat+tui-turn-motions`, `docs-i091-close`, `feat-tui-bars-on-composer-panel`). Left as found: `koteli_infrastructure::tools::GrepCode`, built nowhere, keeps a 10,000-file cap with the same silent stop (deleting it is ask-first); the project's `.gitignore` is not read (the checkpoint). UNVERIFIED: Kilo (S2), Windows.

#### T-427: I-098 S7 — review-change over the Initiative's whole implementation
- **Status**: ✅ done | **Priority**: high | **Area**: the I-098 diff (`d7d2a316..0b4b1a7e`: #725 S2, #728 S4, #729 S4b, #731 S5); fixes only where a finding is verified
- **Desc**: S7 of [I-098](../.agents/plans/2026-12-13-process-audit.md): [review-change](../.agents/skills/review-change/SKILL.md) over the diff from before S1 to S5's merge. Acceptance: each verified finding fixed with a test seen failing first, or deferred by the user, and recorded here.
- **Plan** (under the Initiative's approval): (1) Read the diff and the rules of its paths (architecture, rust, workers, compatibility, docs). (2) Set each approved decision (the plan's A1–A5, B1–B3, C1, D1, D2 as decided, ADR-0025 Decisions 1–6) beside the mechanism that ships, including a stopped turn, a closed client, and a killed daemon. (3) Verify each finding by reading the code around it or reproducing it. (4) Fix each verified finding with a test seen failing first, or ask the user to defer it. (5) Record the findings and their outcome here.
- **Findings** (verified; decided 2026-12-14 by the user, each as recommended): F1, an agent's command in place that changed a file outside its part wrote every changed file back from the snapshot before it, so a file the user or another conversation saved while it ran was reverted with no record, the agent's own write dropped, and the agent blamed (a probe: `seed.txt` back to `seed\n`, "it changed seed.txt"); decided: nothing is written back, the changes stay on disk and in the turn's `/undo`, and the result names the files outside the part. F2, `/undo` commits through the content store, which snapshots the whole project, build output included (a probe: a 4 MiB file under `target/` added 4,194,960 bytes to the store after one undo), against Decision 2; decided: a default daemon's undo applies in the working tree, every precondition checked before its first write, reading only its files. F3, `/undo` does not name what it could not take back (Decision 3's limits), not built in S4 and not deferred; decided: built, the undo record keeping the notes a turn's commands printed in an optional field, `/undo` printing them and, when the turn ran a command, that hidden files' changes are not taken back. F4, the snapshots' git directory is never pruned (156 to 356 KiB per live run of a 32 to 64 KiB project); decided: unreferenced objects older than a day pruned when a turn ends.
- **Done** (2026-12-14): the four findings fixed as decided, each test seen failing on a deliberately broken build first. F1 (`8296c73c`): in place a scoped command records every change and puts nothing back; its result names the files outside the part ("… changed while this command ran, outside the files this agent may change (…): kept as they are, and the turn's /undo takes them back"), and the `agent` call's result names them again (`KeptOutside`). Tests: `a_users_save_while_an_agents_command_runs_is_kept` (with the old put-back: `seed.txt` read `seed\n`), `an_agents_in_place_command_outside_its_files_is_kept_and_named`, e2e `an_agents_command_outside_its_files_is_kept_and_named`. F2 (`3d90e877`, `fc4340d9`): a default daemon's `/undo` applies through `WorkingTreeRepository`, its snapshot scoped to the undo's files; with the store path forced back, the e2e undo test found `commits.jsonl`, 3 trees, and 6 blobs in the runtime store, and the unit test the store created. F4 (`3d18fbd1`): `ProjectSnapshots::prune` (`git prune --expire`), called by `InPlace::end_turn` at each turn's end with a day's age; without it the test read "nothing was pruned: 6 objects"; a prune over this repository's 1,155 files took 31–55 ms. F3 (`e0da1f57`): the ledger notes what no snapshot held and whether a command ran; the undo record keeps `notes` (optional, format 1); `chat_agent.undo` returns `not_taken_back`; the TUI warns of each and `koteli-cli chat` prints `Not taken back:` lines; with the notes dropped, the store test, the e2e undo, the TUI's `undo_notices`, and the CLI's `undo_line` tests each failed. Docs: ADR-0025 now Current, ADR-0024's Status, the conversational agent, the interaction model, the gaps row Done, the CHANGELOG. Checks: core 431, infrastructure 644, protocol 110, application 765, CLI lib 216, TUI 945, e2e `in_place` 7 passed; Clippy clean; the gate passed (12 steps). Not a finding (predates I-098, noted): the risk check does not ask before `~/…` or `$HOME/…` paths, which the policy cannot speak for. UNVERIFIED: `koteli-cli chat`'s `Not taken back:` line on a terminal (its line function is tested, not drawn in a pty); a real model (no live run after S7); Windows.

#### T-426: I-098 S6 — live on LM Studio and Kilo: P1–P10, P30, the greenfield prompt, a re-attach
- **Status**: ✅ done | **Priority**: high | **Area**: none in code; `docs/quality/parity-baseline.md` (a new section), the plan's progress log
- **Desc**: S6 of [I-098](../.agents/plans/2026-12-13-process-audit.md): koteli after S2–S5, live on LM Studio `unsloth/qwen4-35b-a3b` (65,536 tokens) and Kilo `nvidia/nemotron-3.5-super-vl:free`, against the [baseline of 2026-12-07](../docs/quality/parity-baseline.md#baseline-of-2026-12-07) and [P30 of 2026-12-13](../docs/quality/parity-baseline.md#p30-2026-12-13). Acceptance: P1–P10 and P30 run and judged on both models, the greenfield prompt (P12) built and judged by its rubric on both, and a re-attach (`chat --resume` after `ask` was killed mid-turn) followed to the turn's end on both; each cell compared with the baseline's, and each loss recorded.
- **Plan** (under the Initiative's approval): (1) Build `kotelid` and `koteli-cli` at `origin/dev` and copy them out of the shared target. (2) `scripts/parity/run.py --harness koteli` for P1–P10, P12, P30 on LM Studio, and `--harness koteli-kilo` on Kilo. (3) `assets/reattach.py` on both providers. (4) Judge by the runner's hidden tests and P12's rubric by hand; compare with the baseline; record a section in the parity baseline and each loss there. (5) Unload the model and check cleanup.
- **Done** (2026-12-14): koteli and the runner at `f68875ff`, no extension, results in the [parity baseline](../docs/quality/parity-baseline.md#i-098-live-2026-12-14). P1–P10 and P30 passed on both models, no agent started, nothing left running or written outside a run's home, and no run's home (28) held a node key or a file of the old pipeline. LM Studio P1–P10: 1,004 s and 308k tokens against the baseline's 2,040 s and 518k; P1's first request 2,638 tokens against 4,187 (I-091 S4). Kilo P1–P10: 334k tokens against 655k, but 872 s against 339 s, the gateway's (13 of 61 calls over 30 s held 611 s, most writing under 300 tokens). P30 PASS on both (PARTIAL on 2026-12-13): each answer ran `git status --short` and named the user's `README.md` edit; `run_checks` 2.3 s against 5.9 s. P12 by the rubric, by hand, two runs on each: LM Studio PARTIAL (`ff -H`, `ports`), then FAIL at the limit (3,548 s of model calls); Kilo PARTIAL (no tests), then PASS. Re-attach on both: `running` at the kill, followed to the end (30 s, 40 s), exit 0, the terminal in cooked mode; LM Studio's model used the skill and server, Kilo's neither (P25 on Kilo 2 of 4, the known limit). Model unloaded; only the user's daemon left running; no Kilo key on disk under the runs. UNVERIFIED: a second run of each P1–P10 cell; Windows.

#### T-425: I-098 S5 — a default daemon builds no task runtime, keeps no world, and makes no node key (C1, D1, D2)
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/application` (`daemon/bootstrap.rs`, `daemon/application.rs`, `daemon/tasks.rs`, `daemon/agents.rs`, `daemon/chat.rs`, `peers.rs`), `crates/infrastructure` (`node_identity.rs`), `apps/kotelid` (`handler/client_token.rs`), `apps/cli/tests/end_to_end/` (a new test file), docs (configuration, the Semantic World, peers, security model, CHANGELOG)
- **Desc**: S5 of [I-098](../.agents/plans/2026-12-13-process-audit.md), as the checkpoint decided C1, D1, D2. Acceptance: a default daemon (`[subagents] run_coding_task` unset or false) writes no world records, builds no task runtime, and makes no node key; with `run_coding_task = true` the old pipeline runs as before.
- **Plan** (under the Initiative's approval, as plan-change allows a Slice): (1) Bootstrap builds the old pipeline only under `run_coding_task`: the scheduler and task runtime, the workflow driver, the validation and review pipelines (the warm slot, its eviction at start, a Firecracker or OCI validation sandbox), checkpoints, the previous tasks and the resume at start, the coding-task pipeline, the project memory store, and the world (C1). The behavior factory stays, since the chat's turns come from it, without a runtime, world, or memory. (2) Without a runtime: `TaskService` reads through a `RuntimeTaskApi` that has no tasks and refuses one with the reason; `AgentService` lists none; `status` counts none; `shutdown` has no runtime to stop; the world requests answer that a world is kept only with `run_coding_task = true`. (3) `run_checks` in place keeps only the validation's configuration. (4) D2: at start an existing node identity is loaded (a damaged one still stops the daemon) but none is made; it is made when `pair --peer` issues a peer's token or when this daemon first signs a peer request; under `run_coding_task` it is made at start as before. (5) Tests: a new linked file, `default_daemon.rs` (no node files, world records, or task state after a file write and a command, no runtime start in the log, `status` with no node, `pair --peer` making the key it prints, and the old pipeline with `run_coding_task = true`); unit tests for the runtime that has no tasks, the node loaded without being made, and the bootstrap both ways; the tests that create tasks on a default daemon (`application.rs`, `bootstrap.rs`, kotelid `handler.rs`, `http.rs`) moved to `run_coding_task = true`. (6) Each entry point that boots a runtime: `kotelid`, `koteli-cli chat` in process, `ask`, the TUI's tests. (7) Docs and the CHANGELOG.
- **Done** (2026-12-14): bootstrap builds the old pipeline only under `run_coding_task` (one `coding` flag): the scheduler and task runtime, the workflow driver, validation (the warm slot, its eviction at start, a Firecracker or OCI validation sandbox) and review, checkpoints, the previous tasks and the resume at start, the usage log, the coding-task pipeline, the project memory, and the world (C1). The behavior factory stays, without a runtime, world, memory, or node. Without a runtime, `TaskService` reads through `NoTaskRuntime`, `AgentService` lists none, `status` counts none, and shutdown has none to stop; the world requests name the setting; `run_checks` in place keeps only the validation's configuration (the staged checker optional in `ChatService`). D2: `node_identity::load` makes none; `DaemonNode` (`peers.rs`) loads an existing identity at start (a damaged one still stops the daemon) and makes one when `client_token.issue` gets a `peer-` label (`node_for_pairing`) or at the first signed peer request; under `run_coding_task` at start. Linked tests (`default_daemon.rs`, 3), each failing on the code before: "a default daemon made a node key", "a node key was made before any pairing", "a default daemon read the old task records"; then passing. Mutations: no node made at pairing failed "pairing made no node key"; the flag forced on failed the bootstrap unit test ("coding false: Ok(TaskId…)"). Migrated: five bootstrap task tests and the chat pins test to `run_coding_task = true`; the bootstrap status test and the chat delegation test run both ways; kotelid's two task tests through `test_support::coding_daemon`. Entry points: `kotelid` (e2e 129 passed), `ask`, `koteli-cli chat` in process (driven in a pty: three turns answered, exit 0, the terminal given back, no node file), the TUI's tests. Live through two daemons (a temporary test, not committed): a default A made its node key at its first `peer run`, a delegating B ran the task and changed the file, and a default B refused naming `run_coding_task`. Gate passed (12 steps). UNVERIFIED: Windows; the GUI; peers on two machines over TLS; start-up time, not measured.

#### T-424: I-098 S4b — `run_checks` in the project, the hidden-path check, `host`, and `oci` in place (ADR-0025 Decisions 1, 5, 6)
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/infrastructure` (`process/oci.rs`, `tools/workspace_bash.rs`, `tools/command_tool.rs`, `repository/snapshots.rs`, `validation.rs`), `crates/core` (`validation.rs`), `crates/application` (`chat_tools/mod.rs`, `daemon/chat.rs`, `daemon/chat/run_checks.rs`, `daemon/config.rs`, `daemon/bootstrap.rs`), `apps/cli` (`config validate`, end-to-end tests), docs (configuration, workflow, conversational agent, security model, ADR-0025 Status, a migration guide, CHANGELOG)
- **Desc**: S4b of [I-098](../.agents/plans/2026-12-13-process-audit.md), the rest of [ADR-0025](../docs/adr/0025-commands-and-writes-in-the-project.md) after S4. Acceptance: `run_checks` builds in the project where `bash` runs, warm after the model's own build, and makes no warm slot; a command whose words name a hidden path or `.git/` is asked first; `[agent_shell] mode = "host"` is the default, `transactional_host` read as it with a warning; under `oci` a command's changes land in the project and `/undo` takes them back; a migration guide.
- **Plan** (under the Initiative's approval, as plan-change allows a Slice): (1) `AgentShellMode::Host`, the default; `[agent_shell] mode` read through its names, `transactional_host` and `untrusted_host` as `host`, each with a warning from the daemon and `config validate`, as `[router] mode = "decide"` warns. (2) Decision 6: on the host, `bash` asks before a command one of whose words names a path the agent policy hides or `.git/`; a word names a path when it holds a `/`, a `.`, or a glob character, or an entry of that name is in the turn root; `[[command_tool]]` asks the same of its values. (3) `oci` in place: the container keeps its filtered copy, and what the command changed is written to the project under the turn ledger's hold and recorded for `/undo`; an agent's run outside its files keeps nothing, as now; every turn without `run_coding_task` writes in place. (4) Decision 5: `run_checks` runs the validation's enabled checks through the turn's own executor, in the project on the host or in the container under `oci`; with no shell (`mode = "disabled"`) it is not offered; the warm slot stays for `run_coding_task`'s validation. (5) The cap ADR-0025's Consequences gave S4: a file over 16 MiB that is new to a snapshot is left out of it (the size materialized validation refuses), measured before and after on a large untracked file. (6) Linked tests on the fixture model: `run_checks` after a `cargo build` in `bash` builds warm in the project's `target/` and no slot appears; a build agent's `cat .env` is asked and denied without `--yes`; `transactional_host` warns; unit tests for the names, the risk check, `oci` in place through a fake runtime, the checks' runner, and the cap, each seen failing first. (7) A migration guide (the mode's name, writes in place, the warm slots chat turns left, `run_checks` without a shell), docs, CHANGELOG.


## Backlog

None.
- **Done** (2026-12-14): (1) `AgentShellMode::Host` is the default; `[agent_shell] mode` is read through its names, `transactional_host` and `untrusted_host` as `host` with a warning from the daemon and `config validate`. (2) Decision 6: on the host, `bash` asks before a command one of whose words (split at the shell's separators, `=`, `,`, braces) names a path the agent policy hides or `.git/`, read from the turn root and the call's `workdir`, its globs matched against their directory (at most 4,096 entries, else asked); a `[[command_tool]]` asks the same of its values, even `destructive = false`. (3) `oci` in place: `WorkspaceShellRunner::Oci` carries the turn's place; what a command changed in its copy is written to the project under the ledger's hold, each file only if it still holds the copy's bytes, and recorded for `/undo`, with no snapshot; every turn without `run_coding_task` writes in place. (4) Decision 5: `InPlaceProjectCheck` (validation) runs the enabled checks through the turn's executor as `Invocation::Check`, on the host with validation's environment (`check_env`: credential-named variables removed, color off) and the cold limit; the warm slot serves only `run_coding_task`. (5) The cap: a snapshot leaves out a file over 16 MiB it holds nothing of (`git ls-files --others`, `:(exclude,literal)` pathspecs on stdin); a command that changes one is told `/undo` cannot take it back, and it is not recorded. Measured: one untracked 1 GiB file, first snapshot 19.8 s and 1,024 MiB of store before; through the daemon after, the whole turn 0.15 s and 112 KiB. Linked tests, each seen failing first: `run_checks_builds_in_the_project_warm_after_the_models_own_build` (on the slot path: "run_checks built in a warm slot"), `a_command_naming_a_hidden_path_is_asked_first` (stubbed: "a command naming .env ran unasked"), `the_old_shell_mode_name_runs_in_the_project_with_a_warning` (no warning: "the daemon did not warn"); unit tests for the names, the risk check and globs, `oci` in place through a fake runtime, the checks' runner and environment, and the cap. Live on Podman (a temporary test, not committed): an `oci` command in `/workspace` without `.env` wrote `made.txt` and appended `src/util.rs` in the project, `/undo` took both back, and `run_checks` in the container passed every check with an image holding clippy (`rust:1-slim` has none: Lint failed). Gate passed (12 steps). A migration guide and the docs ADR-0025's Consequences name. UNVERIFIED: Windows; rootful Docker; the TUI's confirmation pane for a hidden-path command (seen as `ask`'s denial). Found, not fixed: `WorkspaceExecutor::execute` turns an in-place run's warning (no `git`) into an error, which only tests call.

#### T-423: I-098 S4 — commands and writes in the project, `/undo` from snapshots (ADR-0025 Decisions 1–4)
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/core` (a turn's ledger of changes), `crates/infrastructure` (`repository/` git snapshots, `tools/workspace_bash.rs` in place), `crates/application` (`chat_tools/mod.rs`, `chat_undo.rs`, `daemon/chat.rs`), `apps/cli/tests/end_to_end/` (fixture model, a new test file, `interruptions.rs`), docs (conversational agent, security model, ADR-0025 and ADR-0017 Status, CHANGELOG)
- **Desc**: S4 of [I-098](../.agents/plans/2026-12-13-process-audit.md), building [ADR-0025](../docs/adr/0025-commands-and-writes-in-the-project.md) Decisions 1–4 on the default path. Acceptance: on the fixture model, linked: `git` and a warm `cargo` work in `bash`; writes land as made; `/undo` takes back a turn's file and command writes from snapshots, refused after a later edit; a stopped turn and a killed daemon keep their writes, `/undo` after the restart taking them back; an agent's command held to its files; with `[subagents] run_coding_task = true` the staged path as before.
- **Decided** (2026-12-14, the user, each as recommended): with `[subagents] run_coding_task = true` chat turns keep today's staged path (overlay, commit, pins, `bash` in a copy), so no pipeline code is deleted; undo records stay format 1 (each file's earlier content), rewritten after each write or command so a killed daemon's turn can be undone, and no format 2; S4 split into S4 (this) and S4b (`run_checks` in the project, the hidden-path risk check, the `host` rename with `oci` writing in place, the migration guide).
- **Plan**: (1) Git snapshots (infrastructure): a bare git directory of the daemon's under `~/.koteli/runtime/<project-hash>/snapshots/` with its own index, `--work-tree` the project, the agent policy written as its excludes and `.gitignore` honoured, no user or system git config read; snapshot, changed paths between two, a file's content in one; absent when `git` is not on the `PATH`. (2) A turn's ledger (core): each changed path's content before the turn's first change and after its last, its inverse as the undo store's `FileChange`s; one lock a turn's writes and commands take, so a command's snapshots hold only its own changes. (3) The default turn's workspace (flag off, `oci` not set): file tools write the working tree through the agent policy and the ledger; `bash` and `[[command_tool]]` run in the turn's root, a snapshot before and after each command feeding the ledger; an agent's command that changed a file outside its part has its changes restored from the snapshot before it, with today's message; readers (code graph, explorers, `run_checks`) read the working tree. Without `git`, a command's result says its changes are not tracked for `/undo`. (4) Its transaction: begin opens the ledger, commit and rollback both record the undo (a write kept on disk is never discarded); the undo store replaces a turn's record when it records the same turn again, and the ledger records after each write and command, so a killed daemon's turn is undone after the restart. (5) `start_turn` picks the path: the staged one when `run_coding_task` is on or `[agent_shell] mode = "oci"` (until S4b). (6) Linked tests on the fixture model, each seen failing first: `git status` from `bash` shows the turn's write; a command sees `target/`; `/undo` takes back a file write and a command's, and refuses after a later edit; a stopped turn and a `SIGKILL`ed daemon keep the write and `/undo` after the restart takes it back (the I-092 test pinning "keeps nothing" changes); an agent's command outside its files keeps nothing; the flag keeps `bash` in its copy. Unit tests for the snapshots, the ledger, the in-place executor, and the store's replaced record. (7) Docs and CHANGELOG.
- **Done** (2026-12-14): a default chat turn (neither `[subagents] run_coding_task = true` nor `[agent_shell] mode = "oci"`) writes in place. `ProjectSnapshots` (infrastructure) keep the turn root's files in a bare git directory of the daemon's under `~/.koteli/runtime/<root-hash>/snapshots/`, its own index, no user or system git configuration, excludes the agent policy's lines (`policy_text`, shared with the policy's matcher) and `/.koteli/`; one per root shared by every conversation (`TurnSnapshots`). `TurnLedger` (core) keeps each changed file's first and last content and hands its inverse on after each write and command; `LedgerRepository` writes the working tree through the agent policy and records. `WorkspaceExecutor`'s `InPlace` runner runs `bash` and `[[command_tool]]` in the turn root under the ledger's hold, a snapshot before and after; an agent's command that changed a file outside its part is put back from the snapshot before it; a command dropped by a stop is recorded at the turn's end; without `git` a command says `/undo` cannot take it back and an agent's command is refused. Its transaction keeps the undo record at commit and at rollback alike; `UndoStore::record` replaces a turn's earlier record, in memory and on disk, and a reopened journal keeps a turn's newest. `create_image` writes through the same recorder; `tool_definitions` describes the default turn's `bash`. Linked on the fixture model (`in_place.rs`), each assertion seen failing against every turn staged or a broken in-place runner: `git status` in `bash` shows the turn's earlier write and a second `cargo build` is `Fresh`; `/undo` takes back a command's writes and refuses over a later edit; an agent's command outside its files keeps nothing and is told so; under `run_coding_task` a command runs in a copy as before. `a_daemon_killed_mid_turn_keeps_its_write_and_undo_after_the_restart_takes_it_back` replaces the I-092 test that pinned D34's loss; the world and subdirectory-staging tests moved under `run_coding_task`. Unit tests for the snapshots, the ledger, the in-place runner, the undo store's replaced record, the shared snapshots, and the definitions, each seen failing first. Gate passed (12 steps, 3,840 Rust tests, 269 script tests). UNVERIFIED: a real model (S6). Not built, recorded in ADR-0025's Status: `/undo` naming what it could not take back; a default turn keeps no check runs (they reach only the world, C1).

#### T-422: I-098 S3 — the design of commands and writes in the project (B1–B3)
- **Status**: ✅ done | **Priority**: high | **Area**: `scripts/parity/` (`run.py`, a new project `orders`, a new scenario P30), `scripts/tests/test_parity.py`, a new ADR (`docs/adr/0025-…`), `docs/quality/parity-baseline.md`, dev records; read-only: `crates/infrastructure` (`tools/workspace_bash.rs`, `validation.rs`), `crates/application` (`chat_undo.rs`, `chat_tools/mod.rs`, `daemon/chat.rs`)
- **Desc**: S3 of [I-098](../.agents/plans/2026-12-13-process-audit.md), the findings B1–B3 (and C2) as decided at S1's checkpoint: redesigned through an ADR the user reads before S4 builds it. Acceptance: P30 (a change and its tests in a project with dependencies under git: fix, test, then say what git shows changed) run on six harnesses; an ADR for writes on disk as made, with `/undo` and a stop's kept work.
- **Plan**: (1) The runner gets `prebuild` (commands run in the project after its first commit, so its build output is warm as a user's is) and `uncommitted` (a folder laid over the project after that commit, a change the user left that only `git` shows), with tests. (2) P30 on a new project `orders` with serde, serde_json, and regex: fix the `--min-total` boundary, add a test, run the tests, then say which files `git status` shows changed; judged by the binary's output, hidden tests, a test naming the boundary, and an answer naming `README.md` (the user's uncommitted edit) and the fixed file; `--self-test` FAIL on the fixture, PASS on the reference. (3) P30 live on LM Studio `qwen4-35b-a3b` on koteli, opencode, Claude Code, Codex, pi, and Kilo, with koteli's command costs read from its log. (4) How each reference harness undoes a turn, read from its docs and installed build. (5) ADR-0025, Proposed: commands and writes in the project, `/undo` from each file's earlier content, a stop's and a crash's kept work, `run_checks` in the project, the content store, and the security boundary the private copy held; the user decides before S4.
- **Done** (2026-12-13): the runner's `prebuild` (commands run after the first commit, the user's `CARGO_TARGET_DIR` dropped so the project's own `target/` is built) and `uncommitted` (a folder laid over the project after that commit), and `copy_tree` stamping each copy with the current time (a reference keeping its source's older time looked built already), with a linked test seen failing on the old runner; P30 on a new project `orders` (serde, serde_json, regex; 15 packages locked from the local cache), `--self-test` passing for all 30 scenarios (P30: fixture FAIL, reference PASS), 106 parity unit tests OK. Live on LM Studio `qwen4-35b-a3b` ([parity baseline](../docs/quality/parity-baseline.md#p30-2026-12-13)): opencode, Claude Code, Codex, pi, and Kilo PASS, each naming the user's uncommitted `README.md` from its own `git status`; koteli PARTIAL, its `git status` in the copy answering "not a git repository", and its `run_checks` 5.9 s cold in the warm slot. How each reference harness undoes a turn, read from its docs and installed build: Claude Code checkpoints its edit tools' files per prompt (command-only files untracked); opencode 2.4.6 and Kilo 7.8.18 snapshot the whole tree with `git write-tree` in a git directory of their own, skipped outside git; Codex 0.174.0 and pi 1.8.0 have no file undo (Codex's earlier ghost snapshots read as legacy in its build; UNVERIFIED in its source). A git snapshot of this repository (1,148 files) measured 0.55 s and 11 MB first, 9 ms unchanged, 15 ms with one file changed, 5 ms to restore a file. [ADR-0025](../docs/adr/0025-commands-and-writes-in-the-project.md) written, Status Future, proposed: commands in the project (`transactional_host` read as `host`), writes as made, `/undo` from per-batch snapshots, a stop and a crash keeping what is on disk, `run_checks` where `bash` runs, the risk check asking before a hidden path; the security-boundary, persisted-format, and config changes listed for the user, who accepted all six Decisions as proposed (2026-12-13, "yes"). UNVERIFIED: P30 on Kilo nemotron (S6), and a second run per harness.

### I-098: every process explained or gone

#### T-421: I-098 S2 — the model's path (A1–A5)
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/application` (`router.rs`, `daemon/config.rs`, `daemon/bootstrap.rs`, `daemon/chat.rs`, `daemon/chat/subagents.rs`, `chat_tools/mod.rs`, `code_graph/mod.rs`, `code_graph/tools.rs`), `crates/core` (`chat.rs`, `tool_loop.rs`, `turn_checks.rs`), `crates/infrastructure` (`tools/workspace_bash.rs`), `apps/tui/src/app/config.rs` (the client's tool estimate test), their tests (`apps/cli/tests/end_to_end/` `main.rs`, `harness.rs`, `loop_guards.rs`, a new linked test `model_path.rs`; `crates/core/tests/chat_agent_test.rs`), docs (`docs/agents/conversational-agent.md`, `docs/semantic/interaction-routing.md`, `docs/semantic/context-compiler.md`, `docs/semantic/causal-graph.md`, `docs/semantic/evidence-graph.md`, `docs/architecture/configuration.md`, a new `docs/migrations/2026-12-a-plain-default-turn.md`), `CHANGELOG.md`, dev records
- **Desc**: S2 of [I-098](../.agents/plans/2026-12-13-process-audit.md), the findings A1–A5 as decided at S1's checkpoint. Acceptance: on the fixture model, linked: a default turn's request holds no route line, compiled context, or evidence note; the tools taken out are not offered; a turn whose calls keep failing ends at its limit with an answer; P1's first request measured smaller.
- **Decided** (2026-12-13, the user, each as recommended): `[router] mode` defaults to `off`, with a new migration guide; the compiled context and `world_why` come back under `[subagents] run_coding_task = true`, and a new `[tools] extra` list adds any of the other six tools by name; the failed-rounds stop is dropped for the root turn and its agents alike, so a looping root turn runs to its real limit, 250 model calls (50, then 4 automatic continuations), and an agent to 50. Explore agents keep the code-graph tools, as ADR-0024 Decision 1 says.
- **Plan**: (1) A1: `router_mode` reads an unset `[router] mode` as `off`; `advise` set still routes, `decide` still reads as `advise` with its warning. (2) A2: `turn_context` compiles only under `run_coding_task = true`. (3) A3: `TurnChecks::narrowed_note` and its use in `bash` go. (4) A4: `find_symbol`, `find_references`, `call_graph`, `module_graph`, `data_analyze`, `describe_image` are offered only when `[tools] extra` names them (an unknown name refuses the config, naming the six); `world_why` only under `run_coding_task = true`; the client's estimate (`chat_tools::tool_definitions`) counts the default set. (5) A5: `MAX_FAILED_TOOL_ROUNDS` and the loop's failed-rounds stop go; the identical-call refusal stays. (6) Tests seen failing first: a linked test that a default turn's first request holds no `Routing:` note, no compiled context, and only the default tools; `extra` and `run_coding_task` bring each back; a `bash` run of a narrowed check gets no note; the repeating model of `loop_guards.rs` runs to the turn limit and answers with it; the routing tests of `main.rs` set `mode = "advise"`. (7) P1's first request measured before and after on the real binaries. (8) Docs, the migration guide, the changelog; the gate.
- **Done** (2026-12-13): A1 `router_mode` reads an unset `[router] mode` as `off` (`RouterMode::default()` too); A2 `turn_context` compiles only under `run_coding_task`; A3 `TurnChecks::narrowed_note` and its use in `bash` removed; A4 `ExtraTool` and `[tools] extra` (an unknown name refuses the config naming the six), the code-graph tools and `describe_image` filtered by it in `start_turn`, `data_analyze` by `TurnBase::data_analyze`, `world_why` only under `run_coding_task`, the client estimate without them; A5 the tool loop's failed-rounds stop, `MAX_FAILED_TOOL_ROUNDS`, and `RoundTally` removed. Tests seen failing first: `model_path.rs` (three linked tests: on today's code the question's request carried `["router", "chat_context"]` and 18 tools, and a `[tools]` section stopped the daemon), `chat_agent_test` (5 calls, not 250), `loop_guards.rs` (7 reads, not 249), `workspace_bash` (the note on stderr). Migrated: five routing tests of `main.rs` to `Scenario::advising`, the TUI and `chat_tools` estimate tests, the router config test. P1 measured on the real binaries with a recording stub, `origin/dev` `9a0e6603` against this branch: the first request 15,885 bytes, 18 tools (15,072 bytes of schemas), and a `Routing: answer (… scope ephemeral)` note, then 10,168 bytes, 11 tools (9,261 bytes), no note; the answer the same. Docs: the conversational agent, interaction routing, the Context Compiler, configuration, causal graph, evidence graph, a new [migration](../docs/migrations/2026-12-a-plain-default-turn.md), the changelog. UNVERIFIED: a real model on the smaller request (S6).

#### T-420: I-098 S1 — the audit of unexplained processes
- **Status**: ✅ done | **Priority**: high | **Area**: a new plan (`.agents/plans/2026-12-13-process-audit.md`), the reset plan's program, dev records; read-only: `crates/application` (`daemon/bootstrap.rs`, `daemon/chat.rs`, `daemon/chat/scopes.rs`, `agent/factory.rs`, `world.rs`), `crates/core` (`tool_loop.rs`, `chat.rs`), `crates/infrastructure` (`tools/workspace_bash.rs`, `validation.rs`)
- **Desc**: S1 of [I-098](../.agents/plans/2026-12-13-process-audit.md), asked by the user (2026-12-13: "go ahead with the audit of unexplained processes"). Acceptance: each process a default turn, its commits, and the daemon run unasked, with when it runs, what it costs, what the reference harnesses do, and a recommendation, recorded for the user to decide.
- **Done** (2026-12-13): [the audit](../.agents/plans/2026-12-13-process-audit.md#findings), 16 findings in four groups. Evidence: the code at `c3c17ae6`; `kotelid` and `koteli-cli` built there and run in a scratch home on a recording stub that kept every request (two turns on a small crate, five on a clone of this repository); 168 kept koteli parity runs (2,942 tool calls, 667 `bash` commands); the sizes under the user's `~/.koteli/runtime`; the reference harnesses' docs. Largest: every `bash` call runs in a fresh copy of the project with no `.git`, `target/`, or `node_modules/`, so `git` fails (30 commands in 10 runs) and every `cargo` starts cold (`cargo check -p koteli-shared` 7.7 s each time through `bash`, 0.24 s warm in the directory), and `run_checks` keeps a second build (20 GB in one project); the router's verdict reaches the model on every turn and a turn it scopes ephemeral later leaves the model's context; a message naming a file adds a Semantic World block that says only that a commit passed; seven of 18 tools, about 1,450 tokens a request, had 21 calls in 168 runs; the guards ended three runs with no answer; the old pipeline is built at every start though no default turn uses it. Every scratch process stopped; the user's `~/.koteli` untouched. Next: the user decides each finding.

### I-091: subagents

#### T-419: I-091 S5 — the review of subagents
- **Status**: ✅ done | **Priority**: high | **Area**: the I-091 diff, `c0e3ccb3` (I-091 approved, S1 started) to S6's head `9c632c21`, 65 files; the files a verified finding's fix touches, with their tests and docs; dev records
- **Desc**: S5 of [I-091](../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13), its review Slice. Acceptance: review-change over the Initiative's whole implementation (the diff from before S1 to S6's merge); each verified finding fixed with a test seen failing first or deferred by the user, recorded here.
- **Plan**: (1) Read the whole diff against the rules of its paths (architecture, rust, clients, compatibility) and ADR-0024's Decisions 1–7 with S6's change to Decision 3, setting each decision beside the mechanism that ships, closing and stopping included. (2) Verify each finding by reading the code around it or reproducing it; drop what cannot be supported; problems older than I-091 in a separate note. (3) Fix each verified finding on this branch with a test seen failing first, or ask the user to defer it. (4) Gate; record the findings and their outcomes here.
- **Done** (2026-12-13): reviewed `c0e3ccb3..9c632c21` (65 files) against the rules of its paths and ADR-0024 Decisions 1–7; five findings, each verified, all fixed: (F1) Decision 4 said no agent had a budget of its own, against S6's change to Decision 3: reworded. (F2) an agent whose request passed the context warning was told one request late, the loop taking its messages before it checks the context, and the reads it asked for in between ran: a unit test on a 10,000-token window failed the explorer with `Context overflow: 10392 tokens, limit 10000`; its calls are now refused from the response that reached any bound, so the budget's e2e now counts 2 steps and 4 requests and the turn's tokens 400.0k. (F3) a turn stopped while its change agents ran rolled back everything they wrote, agent 1 done and agent 2 stalled, though `ask` said it kept the turn's changes and Decision 4 says a stop keeps them (linked: `a_stopped_turn_stops_its_change_agents_and_keeps_what_they_wrote` failed, `notes/a.md` missing); `Tool::stopped_result` lets a call the turn stopped leave work to keep, the `agent` tool naming each agent's changed files from a snapshot taken as its call started, and the stop then closes the batch, the call's result kept in the session and its writes committed; with no stopped work the turn rolls back as before (core tests for both). (F4) with `parts` as a string the TUI heading read `Agent` and `koteli-cli chat` printed the JSON: `chat_tools::change_parts`, the daemon's reader, now names the files in both (tests seen failing). (F5) the change-agents migration guide said a turn without `bash` has no `agent`: corrected, the user approving (2026-12-13: "Correct it in place"); its "kept on a stop" holds since F3. Mutations of the stop's close, the tool's stopped result, and the refusal before the agent is told were each caught. Full gate passed (12 steps, 3,822 Rust tests, 268 Python). UNVERIFIED on a real model: a stop while change agents run, and an agent's calls refused at the context warning.

#### T-418: I-091 S6 — an agent's reading bounded, its tokens in the turn's, and `parts` sent as a string taken
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/core` (`tool_loop.rs`, `chat.rs`), `crates/application` (`chat_tools/agent.rs`, `daemon/chat/subagents.rs`, `daemon/chat/agent.rs`, `daemon/chat.rs`), `apps/cli/tests/end_to_end` (`fixture_model.rs`, `subagents.rs`), docs (`docs/agents/conversational-agent.md`, ADR-0024), `CHANGELOG.md`, `dev/gaps.md`, dev records
- **Desc**: S6 of [I-091](../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13), added by the user after S4 (2026-12-13: "go ahead with the fix slice and drop the P27 criterion"), from S4's findings ([subagents live](../docs/quality/parity-baseline.md#subagents-live-2026-12-13)): an explorer read for 23 minutes and 1.45M tokens; Kilo's model sent `parts` as a string of JSON in 6 of 10 change calls, each refused; a turn's usage left out its agents' calls.
- **Plan**: (1) `koteli_core::tool_loop::ToolSpend`, tokens a turn's tools spent on models of their own: the tool loop adds it to its count after each round of tool calls and reports it, and `ConversationalAgent::with_tool_spend` gives the root's turn one, so its `TokenUsage`, the `done` line, and the session's total hold its agents' calls (a stopped turn counts none of its tokens, the root's included, as before). (2) Each agent adds its model calls to the turn's `ToolSpend` and to the daemon's chat usage, and carries the root's context window. (3) An agent that has spent 300,000 tokens, whose request reaches the context warning, or that is two turns from its turn limit is told once to answer now from what it has; its tool calls after that are not run, and its answer says it stopped. (4) `agent`'s `parts` given as a string holding the JSON list is taken as that list, a backslash JSON has no escape for dropped (found live mid-slice: every string Kilo's model sent, S4's six and this run's four, escaped a backtick, so JSON alone took none). Tests: linked, an explorer reading on told at its budget to answer, its answer the call's result; the turn's tokens in `koteli-cli chat` holding the explorer's; a change call with `parts` as a string runs its agents; units for the loop's count, the parse, and the context and turn-limit triggers; each seen failing first.
- **Done** (2026-12-13): built and linked on the fixture model; on Kilo ([after S6](../docs/quality/parity-baseline.md#after-s6)) P27 and P29 twice and P28's re-attach once, every run PASS. An agent that has spent 300,000 tokens, whose request reaches 80% of the turn's context window, or that is two turns from its limit is told once to answer from what it has; its tool calls after that are not run, and its result says what it stopped at. Each agent's model calls count in the turn's tokens (the `done` line, the session's total) and the daemon's chat usage; live, the re-attached P28 read `done · 52.5k tokens` where S4's read 29.0k, the root's alone. `parts` sent as a string holding the JSON list is taken, a backslash JSON has no escape for dropped: the first live P29 run found the JSON-only read refusing all four strings Kilo's model sent, each escaping a backtick, as S4's six had; all ten read as their lists when replayed. Linked: an explorer reading on told at its budget, its next call not run; the turn's tokens in `koteli-cli chat` holding the explorer's; `parts` as an escaped string running its agents; units for the loop's count, the parse, the context and turn-limit triggers, and the daemon's usage; eight mutations each caught, and the escape repair's two tests seen failing without it. Full gate passed (12 steps, 3,818 Rust tests, 268 Python). UNVERIFIED on a real model: an agent told to answer at its budget or context (no live agent came near either), and a string of `parts` taken live (the second P29 run sent lists).

#### T-417: I-091 S4 — subagents live on LM Studio and Kilo
- **Status**: ✅ done | **Priority**: high | **Area**: `scripts/parity/` (`harnesses.py`) and `scripts/tests/test_parity.py`, `crates/application` (`daemon/chat/subagents.rs`: a log line per agent step and per agent model call), docs (`docs/quality/parity-baseline.md`, ADR-0024), `dev/gaps.md`, dev records
- **Desc**: S4 of [I-091](../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13). Acceptance: live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P27–P29 rerun on koteli and compared with S1; koteli's P1–P10 rerun once and compared with the baseline; the greenfield prompt judged by its rubric; a client detached while a subagent runs re-attaches and follows the turn to its end.
- **Plan**: (1) The daemon logs each agent's step (`agent tool call`, the agent and the tool), and the runner's koteli reader counts agents from the daemon's log: explorers by `an explorer starts`, change agents by `change agents start parts=<n>`, an `agent` call that started none as refused; its tool calls the root's, an agent's apart; each read seen failing on a fixture first. (2) Build at this branch's head; run `run.py --harness koteli` on LM Studio (`qwen/qwen4-35b-a3b`, the baseline's load) and `--harness koteli-kilo` on Kilo `nvidia/nemotron-3.5-super-vl:free`, scenarios P1–P10, P12, P27–P29, once each. (3) `reattach.py --scenario P28` on each model, killing `ask` while an agent runs, and `chat --resume` following the turn to its `done` line. (4) Record each verdict beside S1's and the baseline's in `parity-baseline.md` with koteli's losses and findings; update ADR-0024's verification and the gaps row. No product behavior change beyond the log line.
- **Done** (2026-12-13): measured ([subagents live](../docs/quality/parity-baseline.md#subagents-live-2026-12-13)). The daemon logs each agent's tool call and model call, and the runner counts koteli's agents from their start lines (one change call, one agent per part) and adds the agents' tokens to the run's, each read seen failing on a fixture first. On LM Studio `unsloth/qwen4-35b-a3b` and Kilo nemotron, P27–P29 twice, P1–P10 and P12 once: every P27–P29 run PASS; asked for agents, the root handed the parts to change agents in all eight P28 and P29 runs (one Kilo P29 run made two of four files itself after refused calls), one after another on LM Studio and at once on Kilo, three at most, their largest requests 2,584–6,299 tokens; P1–P10 all PASS on both, LM Studio 2,013 s and 517k against the baseline's 2,040 s and 518k, the tool 54 tokens a request; P12 FAIL at the limit on LM Studio, PARTIAL on Kilo (no tests); a client killed while an agent ran re-attached and followed the turn to its end on both, the result passing P28's checks. Open for the user: P27 went to an explorer in 1 of 4 runs, so the exit criterion on the root's largest request held once; an explorer's reading is bounded only by its turn limit (23 minutes, 1.45M tokens, a request of 88,608); Kilo's model sent `parts` as a string of JSON in 6 of 10 calls, each refused; a turn's usage line and token budget leave out its agents' calls.

#### T-416: I-091 S2 — explorers, and every agent's steps folded under its call
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/core` (`tool.rs`, `tool_loop.rs`), `crates/application` (`chat_tools/agent.rs`, `chat_tools/mod.rs`, `daemon/chat/subagents.rs`, `daemon/chat/coding_task.rs`, `daemon/chat.rs`), `apps/cli` (`commands/ask.rs`, `commands/chat/render.rs`, `commands/chat/transcript.rs`, `tests/end_to_end/`: `fixture_model.rs`, `subagents.rs`), `apps/tui` (`model/chat/entry.rs`, `events.rs`, `mod.rs`, `view/chat/tool_calls.rs`, `tool_calls/heading.rs`, and tests in `events/tests.rs`, `view/chat/tests.rs`, `app/config.rs`), docs (`docs/agents/conversational-agent.md`, `docs/architecture/configuration.md`, ADR-0024), `CHANGELOG.md`, `dev/gaps.md`, dev records
- **Desc**: S2 of [I-091](../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13) ([ADR-0024](../docs/adr/0024-subagents.md) Decisions 1, 3, 5, 7). Acceptance: on the fixture model, linked: an `agent` call of the explore kind runs a second loop with the brief (D50) and reading tools only; its tool output never enters the root's request, its final answer is the call's result; a write, a command, or a nested `agent` call refused; a stopped turn stops it. The TUI and `koteli-cli chat` show its steps folded under the call, screens captured.
- **Plan**: (1) `koteli_core::tool::Tool::call_concurrency(&args)`, defaulting to `concurrency()`, read by the tool loop, so `explore` calls of one response run together and a `change` call runs alone (Decision 1). (2) `chat_tools/agent.rs`: the `explore` kind, `{ kind, prompt }`, offered wherever the turn may read; `change` only where it may write and run commands; a malformed or unoffered kind refused, saying why. (3) The explorer: the root's loop on the turn's model with its own prompt, the project's instructions and memory, the root's prompt as its brief, and the reading tools only (`read_file`, `search_files`, `grep_code`, the code-graph tools); any other call refused as an unknown tool; its final answer the call's result, cut at 8 KiB saying so. (4) One count of agents at once per turn, shared by explorers and change agents (one at a time on a local provider unless `local_at_once`, else three). (5) Every agent's step published as a `ToolProgress` line under its call, each agent with an id of its own, no wire change; the change agents' lines move there from the live output. (6) Clients: `koteli-cli chat` and `ask` print an `agent` call's lines without a task prefix; the TUI's heading names an `agent` call's prompt or parts, and a view test captures the folded lines. Tests: the loop's per-call concurrency and the arguments (unit); linked on the fixture model for each acceptance item, explorers recognized by their prompt; the TUI view test; `koteli-cli chat` driven in a pty against a throwaway stub model for the screen.
- **Done** (2026-12-13): `agent`'s `explore` kind in every daemon turn that may read (`change` still only where it writes and has `bash`): an explorer is a tool loop on the turn's model from the prompt alone, guided by the project's instructions and taught memory, with `read_file`, `search_files`, `grep_code`, and the code-graph tools on the turn's overlay; its answer is the call's result, cut at 8 KiB saying so; it is never confirmed, and a write, a command, or a nested `agent` call is refused as an unknown tool. `Tool::call_concurrency(&args)` lets the core loop run explore calls of one response together and a `change` call alone; one semaphore per turn bounds every agent (`local_at_once` locally, 3 elsewhere). Every agent's steps are `ToolProgress` lines under its call, one task id per agent, no wire change; `koteli-cli chat` and `ask` print an `agent` call's lines without the task label, and the TUI heads the call `Exploring <prompt>` / `Changing with agents <files>`. The TUI screen test found that progress appended to a call's entry stopped its JSON arguments parsing (a `run_coding_task` call too drew as its raw name and JSON once its steps arrived) and that trimming cut the multi-line arguments to their first line; the entry is now split at the progress marker, steps drawn under the heading and folded when the call ends. Evidence: linked, 11 subagent scenarios passed, 4 new (an explorer's read never in the root's requests and its brief without the conversation, reading tools only, unasked, steps printed under the call; write, `bash`, and nested `agent` refused with nothing changed; two explorers at once remotely and one at a time locally; a stopped turn stopping it), each seen failing on a mutation (write tools given, reads leaked into the answer, explore exclusive, the local limit ignored, explore confirmed, the task label kept, the explorer spawned); unit tests for the loop's per-call concurrency, the kinds and arguments, the CLI label, TUI trim and parse, each seen failing on a mutation; the TUI drawn at 80x24 while running and finished, and `koteli-cli chat` driven in a pty against a throwaway stub, exit 0 with the terminal restored; the full gate passed (12 steps, 40 Rust suites, 3,810 tests, 267 Python tests). UNVERIFIED: a real model (S4), the GUI's drawing of an agent's steps, the Windows terminal acceptance suite.

#### T-415: I-091 S3 — change agents, and `run_coding_task` off the default turn
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/core` (`task_policy.rs`), `crates/infrastructure` (`tools/workspace_bash.rs`), `crates/application` (`chat_tools/agent.rs`, `chat_tools/coding_task.rs`, `chat_tools/mod.rs`, `daemon/chat/subagents.rs`, `daemon/chat/agent.rs`, `daemon/chat/coding_task.rs` and `coding_task/approval.rs` (the session allow, `ask_action`), `daemon/chat.rs`, `daemon/config.rs`, `daemon/bootstrap.rs`), `apps/cli` (`commands/ask.rs`, `tests/end_to_end/`: `fixture_model.rs`, `harness.rs`, a new `subagents.rs`, the delegating scenarios), `apps/tui` (`app/config.rs` test, `tests/support/terminal_harness.rs`), docs (`docs/agents/conversational-agent.md`, ADR-0024, `docs/architecture/configuration.md`, a new `docs/migrations/2026-12-change-agents.md`, `docs/INDEX.md`), `CHANGELOG.md`, `dev/gaps.md`, dev records
- **Desc**: S3 of [I-091](../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13), first since S1's checkpoint ([ADR-0024](../docs/adr/0024-subagents.md) Decisions 1–6). Acceptance: on the fixture model, linked: the change kind with two independent parts runs one agent per part at once on a remote provider and one after the other on a local one (`local_at_once` raising it), each able to write only its part's files (another path refused), its writes in the root turn's staged writes, each confirmed as the root's are and named by agent, undone by one `/undo`; coupled parts run, each brief naming the other parts' files it uses; fewer than two parts, or two naming one file, refused; one check runs when all are done and its result is the call's; `run_coding_task` is not in a default turn's tools (D49).
- **Plan**: (1) `WorkspaceExecutor`/`WorkspaceBash::with_write_scope`: a command that changed a path outside the scope stages none of its changes, its output kept and the paths named. (2) `chat_tools/agent.rs`: the `agent` tool's definition (the `change` kind only until S2) and its arguments: two or more parts, each a `prompt` and the `files` it may create or change, normalized as `run_coding_task`'s targets; fewer than two parts, a part with no file, a directory, or a file in two parts refused, naming why. (3) `TurnWorkspace` keeps what a part's tools need (the tool repository and a write-scoped `bash`), so a part gets the reading tools, `write_file`/`edit_file` limited to its files, and `bash` limited the same way, all on the root turn's overlay. (4) `daemon/chat/subagents.rs`: the tool that compiles each part's brief (the root's prompt, the part's files as `file:` blocks, the other parts' files it uses by the plan's coupling, said to change at the same time, and the code map of its files), runs each part's loop on the turn's model with the project's instructions and memory, one at a time on a local provider unless `[subagents] local_at_once` raises it and at most three at once elsewhere, sends each destructive call's confirmation through the turn's event channel with the agent named (the session's allow applying), streams one line per agent step as the call's live output, then runs `run_checks` once and returns each agent's answer, the files it changed, and the check. (5) `daemon/chat.rs`: `agent` offered where the turn may write and run commands; `run_coding_task` only under `[subagents] run_coding_task = true`; the auto prompt names `agent`. (6) `[subagents]` in `koteli.toml` (`local_at_once`, `run_coding_task`) and a migration guide. Tests: the scope (unit), the arguments (unit), and linked scenarios on the fixture model for each acceptance item; the fixture model knows a chat turn by its prompt rather than by `run_coding_task`, and the scenarios that delegate set `run_coding_task = true`.
- **Done** (2026-12-13): `agent` (`change` kind) in daemon turns whose workspace writes and has `bash`: 2–8 parts, each a prompt and 1–32 files, fewer than two parts or a file in two refused before any agent starts; one tool loop per part on the turn's model, guided by the project's instructions and taught memory, from a brief of its prompt, what its files share with the other parts' by the plan's coupling (`task_policy::target_joins`), each file as a `file:` message, and the code map; its tools the turn's reading tools, `write_file`/`edit_file` held to its files, and a `bash` whose run keeps none of its changes when it changed a file outside them (`WorkspaceExecutor::with_write_scope`), all on the turn's overlay; each destructive call asked through the turn's channel naming the agent, one question at a time, a session allow shared through `ProgressSink` both ways; one at a time on `lm-studio`/`ollama` unless `[subagents] local_at_once` (1–8), else 3; `run_checks` once at the end; `run_coding_task` only under `[subagents] run_coding_task = true`, the auto prompt naming `agent`, `koteli-cli ask` counting a denied `agent` as a refused change. Evidence: `apps/cli/tests/end_to_end/subagents.rs`, 7 linked scenarios on the real `kotelid` and `koteli-cli` (two parts at once on `stub` with each write asked by `agent 1 (src/util.rs)`/`agent 2 (notes/a.md)` and one check, one at a time on `lm-studio` and two with `local_at_once = 2`, a write past its files refused, both refusals, the coupled briefs, one `/undo` taking both back, `run_coding_task` only under its setting); the three behavior scenarios and the coupled one seen failing under mutation, the scope and argument unit tests seen failing first; the whole linked suite 108 passed with 18 delegating scenarios moved onto `[subagents] run_coding_task = true` (`harness::DELEGATING`). Not run: a real model (S4); the Windows terminal acceptance suite, whose `koteli.toml` now sets `run_coding_task = true`; `automate` mode answering an agent's question (by the same forwarder path, untested).

#### T-414: I-091 S1 — subagents measured on six harnesses, and the design
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), docs (`docs/quality/parity-baseline.md`, a new ADR), `dev/gaps.md`, dev and plan records
- **Desc**: S1 of [I-091](../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13): each harness adapter counts the subagents its harness started, of which kind, from the harness's own record, and the root's largest request in tokens; P27 (a broad question across P11's repository), P28 (three independent changes to `ledger`, agents asked for), and P29 (P3's coupled change to `shapes`, a split asked for). Acceptance: `run.py --self-test` judges P27's, P28's, and P29's fixtures FAIL and their references PASS; each adapter's count tested on a recorded transcript; live on LM Studio, P27–P29 and P13 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page with each run's subagents and the root's largest request; the design in a new ADR with D48–D52.
- **Done** (2026-12-13): each adapter's `subagents` (kind to count) and `largest_request` read the harness's own record: koteli's `kotelid.log` (`run_coding_task`, `agent`, a refused delegation its own kind), Claude Code's main transcripts (`Agent`/`Task` by `subagent_type`, each tool use once by id, the files under `subagents/` and records marked `isSidechain` left out, cached input counted once), opencode's and Kilo's databases (each with its own tables; `task` and `subagent` calls in root sessions, a resume or an empty call starting none, an unrecognised child session counted), Codex's rollouts (`spawn_agent`, and a rollout whose first prompt another's command passed on as `codex exec (shell)`), and pi's sessions (`pi -p` in a `bash` call); `--recount` reads kept runs again. P27, P28, and P29 with fixtures FAIL and references PASS in `--self-test`; 104 runner tests pass, each new reader seen failing on a mutation. Live: [parity baseline](../docs/quality/parity-baseline.md#subagents-2026-12-13) (LM Studio `qwen4-35b-a3b` at 65,536 tokens, four slots; Kilo nemotron); the design in [ADR-0024](../docs/adr/0024-subagents.md), a Subagent glossary entry, and a [Subagents](gaps.md#subagents) ledger section (Design).

### I-097: extensions and a project's servers

#### T-413: I-097 S5 — the review of the Initiative's whole implementation
- **Status**: ✅ done | **Priority**: high | **Area**: review of `git diff 4a358745..ba8ce234` (S1–S4); `apps/cli` (`commands/extension.rs`, `tests/end_to_end/extensions.rs`), `crates/infrastructure` (`extensions/`, `mcp/servers.rs`), `crates/application` (`extensions.rs`, `daemon/application.rs`), `apps/tui` (`app/chat/daemon_list.rs`, `update/chat/slash.rs`), docs (`docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`), `CHANGELOG.md`, dev records
- **Desc**: S5 of [I-097](../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers), the review Slice an Initiative closes on. Acceptance: review-change over the Initiative's whole implementation; each verified finding fixed with a test seen failing first or deferred by the user, recorded here. Known from S4: the start-time wording.
- **Done** (2026-12-12): review-change over `4a358745..ba8ce234` (62 files in `crates/`, `apps/`, `scripts/`). Fixed, each with a test seen failing first: (1) `koteli-cli extension add`, `remove`, `enable`, and `disable` ignored `--daemon <remote>` and changed this machine's `~/.koteli`, saying the next turn had the change while the remote's turns never saw it (`add` exited 0 and installed here); they are now refused with exit 2, naming the remote, and `list` still asks it (a CLI unit test; the linked `a_remote_named_with_daemon_is_never_changed_from_here`); (2) an extension server that could not start was seen nowhere but an info log: `/mcp` lists the user's and the project's servers only, and `/plugins` and `extension list` said `offered`; the listing now starts each as a turn would, as `mcp.list` does the user's, and shows it `running` with its tools or `failed` with why (`McpServers::extension_states`; tests in `mcp::servers` and the application's listing, and the linked `/plugins` test now asserting `running` through the daemon, seen failing with the daemon's wiring removed); (3) `extension add`'s question and the conversational agent page said servers start "when a turn first uses one", where they start with the first turn that offers their tools, called or not; reworded, its unit test asserting the whole question; (4) the TUI's `/mcp`, given the project's servers by S2, printed a notice a line into a pane that keeps 4 notices, newest on top, so with 4 pending servers the first's command line, the one the user approves, never showed and the listing read upside down; it is now one notice, the project's servers first (`mcp_shows_every_pending_servers_command_line_on_top` draws it at 80x24 and 120x40; it failed with the header and `alpha` missing); (5) `add`, `remove`, `enable`, and `disable` each read, changed, and wrote `extensions.toml` with no lock between processes, so two at once could lose one's change, a `disable` leaving the extension enabled; each now holds `~/.koteli/extensions/.lock` (std `File::lock`, no new dependency) while it changes the records (`a_records_change_waits_for_the_lock_another_holds`: the `disable` wrote at once while another held the lock). On the real binaries in a scratch home: `extension list` against a scratch `kotelid` showed `server gone (failed): /nonexistent/koteli-s5-server — … did not start: No such file or directory (os error 2)` and `server release-info (running)`; `--daemon elsewhere extension disable` exited 2 naming the remote; the `add` question read the new words and installed nothing after `n`; no process left. Checked and dropped: `approve` reads `.mcp.json` again at approval, which D47 says ("as the file holds it now"); the git clone (`--`, `ext::` refused, no submodules, no prompt) and the copy (links left out, `.git` skipped, 10,000 files and 100 MiB) hold; every command line shown for approval is escaped, and the TUI's buffer drops control characters; `kotelid`'s three new methods only parse and call the application; the client refuses each on a daemon without its feature. Left as found, older than I-097: `McpServers::ready` holds the slots lock while a server starts (I-096); the TUI's `/skills` prints a notice a line (I-095); `daemon::chat::tests::a_chosen_unattended_mode_travels_with_a_send_and_an_import` failed once in a parallel run of the TUI's tests and passed 3 of 3 alone. UNVERIFIED: the TUI's `/mcp` on a real terminal (drawn in `TestBackend` only); the lock on Windows (`LockFileEx` behind `File::lock`, not run there).

#### T-412: I-097 S4 — extensions and a project's servers live on LM Studio and Kilo nemotron
- **Status**: ✅ done | **Priority**: high | **Area**: the parity runner (`scripts/parity/run.py`, `scripts/parity/harnesses.py`: koteli's package and approval, `--package-from`, `--unapproved`), `scripts/tests/test_parity.py`, live evidence, docs (`docs/quality/parity-baseline.md`, ADR-0023), `dev/gaps.md`, dev records
- **Desc**: S4 of [I-097](../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers). Acceptance: live on LM Studio `qwen4-35b-a3b` and Kilo nemotron, P25 and P26 rerun on koteli and compared with S1, and P26 once with no approval (koteli asks for `/mcp approve release-info`, no `bash` call runs the server); koteli's P1–P10 rerun once with `release-tools` installed and compared with the baseline; the greenfield prompt judged by its rubric; a client detached mid-turn re-attaches and follows the turn to its end.
- **Live** (2026-12-12): the runner's koteli adapter was still S1's placeholder (no package, no approval); it now runs `koteli-cli extension add --yes` and `koteli-cli mcp approve`, and `--package-from` and `--unapproved` were added (`ab6ab788`, four runner tests each seen failing on a deliberate break, 97 pass). Built at `a434d25b`. P25 PASS on LM Studio (154 s · 27k) and Kilo (249 s · 30k), the skill read and the server called once (S1: FAIL in 2 of 2 and on Kilo). P26 PASS on LM Studio (44 s · 14k) and Kilo (38 s · 22k), the server not started by `mcp list` before approval (S1: PARTIAL, the server run with `bash`). P26 unapproved: on both the server never started and the answer asked for `/mcp approve release-info`, no `bash` call running it. P1–P10 with `release-tools` installed: all PASS, 1,514 s and 454k (baseline 2,040 s and 518k), nothing of the extension used, each call 368 input tokens larger (4,501 against 4,133 on P1's first call, a control run on the same build). P12 by the rubric: LM Studio PARTIAL within the hour (3,575 s; `big --dirs` lists files, 29 of 30 tests pass), Kilo PASS (2,192 s, 41 model calls taking 2,141 s; README errors only). A client killed 20 s into P25's turn on Kilo re-attached with `chat --resume` in a pty and followed it 302 s to `done · 1 file changed`, the skill read and the server called; exit 0, termios restored. Findings for S5: `extension add` and the conversational agent page say an extension's servers start "when a turn first uses one", where they start on the first turn offering their tools. Recorded: the extension's per-call cost; a model searching the whole disk with `find /` before calling `skill`. Every run exited 0; none left a process or wrote outside its home; the scratch Kilo keys were removed. A third Kilo run of P25's turn (P85's re-attach script, run to check it) re-attached and followed the turn 181 s to its end, its model using neither the skill nor the server: P25 on Kilo PASS in 2 of 3.

#### T-411: I-097 S3 — extensions: Claude Code plugin folders, `koteli-cli extension`, and `/plugins`
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/infrastructure` (a new `extensions` module, `mcp/`), `crates/application` (`skills.rs`, `daemon/`), `crates/protocol`, `apps/kotelid`, `crates/client`, `apps/cli`, `apps/tui`, docs (ADR-0023, `docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`, `docs/architecture/configuration.md`, `docs/glossary.md`), `CHANGELOG.md`, dev records
- **Desc**: S3 of [I-097](../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers) (ADR-0023 decisions 1–4 and 6, D43–D46): a Claude Code plugin folder in `~/.koteli/extensions/<name>/`, its state in `~/.koteli/extensions.toml`, read when each turn starts; its `skills/` found as the user's after the user's own folders, its `.mcp.json` read by S2's reader with `${CLAUDE_PLUGIN_ROOT}` as its folder, each call confirmed; a server name `koteli.toml` or an earlier extension holds skipped and reported; a malformed `plugin.json` or `.mcp.json` skips that extension. `koteli-cli extension add <path | git URL> [--yes]` (lists each skill and server command line, copies only after a yes, a git source pinned to its commit), `list`, `remove`, `enable`, `disable`; `extension.list` behind the `extensions` feature; `/plugins` in the TUI and `koteli-cli chat`, the migration hint gone. Acceptance: on the fixture model, linked, with a Claude Code plugin folder: `koteli-cli extension add <path>` lists each server's command line and copies only after a yes; the next turn, with no restart, has the extension's skill and its server's tools, each call confirmed, its `.mcp.json` read by S2's reader; `disable` and `remove` take them out of the next turn; a malformed `plugin.json` or `.mcp.json` is skipped and reported; a git source is pinned to its commit. `/plugins` in the TUI and `koteli-cli chat` and `koteli-cli extension list` show each extension, the hint gone, screens captured.
- **Done** (2026-12-12): `koteli-infrastructure`'s `extensions` reads each folder in `~/.koteli/extensions/` and `extensions.toml` (`schema_version` 1: `source`, `commit`, `enabled`, saved atomically) as each turn starts; a folder whose manifest or `.mcp.json` is not valid, whose manifest names another name, or whose name is outside `[A-Za-z0-9_-]{1,64}` is skipped with why, and no extension loads while the records cannot be read. S2's reader takes `${CLAUDE_PLUGIN_ROOT}` and the bare servers map for an extension, and now refuses a `.mcp.json` that is not a JSON object. `McpServers::with_extensions` adds an enabled extension's servers to each turn (each call confirmed, `allow` emptied), a name the user's `[mcp_servers]` or an earlier extension holds skipped and reported, a project's server of an extension's name `shadowed` and refused by `approve`; `SkillFolders` adds each loaded extension's `skills/` as the user's after the user's own. `install` stages in `.staging-*` and renames, links left out and listed, no `.git`, 10,000 files and 100 MiB at most; a git source cloned with `--no-recurse-submodules`, `ext::` refused, pinned to `rev-parse HEAD`; `remove` moves aside before deleting. `extension.list` behind the `extensions` feature (client refuses an older daemon); `koteli-cli extension add|list|remove|enable|disable`; `/plugins` in `koteli-cli chat` (in-process and `--resume`) and the TUI, whose migration hint list is now empty; `/mcp` gives a shadowed server's reason. Tests: 9 in `extensions::tests`, 2 in `mcp::servers` (an extension's server reaching the next turn until disabled or removed; a name the user holds stays the user's and an extension's shadows the project's), 2 in `mcp::project`, 2 in protocol plus the `extension-list.json` fixture, 3 in the application (listing, preview, skill order), 1 client, 4 CLI, 3 TUI, and 6 linked in `apps/cli/tests/end_to_end/extensions.rs` (add shows each command line and installs only after `y`, the next turn has the skill and confirmed tools with no restart; disable, enable, remove; a broken extension skipped and listed while the good one loads; a `koteli.toml` name stays the user's; a local bare repository cloned and pinned; `/plugins` in-process and resumed), each seen failing on a deliberate break (the user-name check, the `.mcp.json` skip, `enabled`, the commit, the yes, the extension skills folder, the client's feature gate, the TUI's `/plugins`). Screens: `/plugins` in `koteli-cli chat` in a 100x30 pty (exit 0, termios restored, no colour left set) and the TUI's notice at 80x24 and 120x40 in the `TestBackend` test. UNVERIFIED: the TUI on a real terminal; a remote https git source (only a local bare repository is cloned); Windows paths. Left as found: `/mcp` and `/skills` in the TUI print a notice a line into a four-notice, eight-row pane shown newest first, so a long listing loses its head and reads upside down.

#### T-410: I-097 S2 — a project's `.mcp.json` servers, pending until approved
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/infrastructure/src/mcp/`, `crates/application/src/daemon/`, `crates/protocol`, `apps/kotelid`, `crates/client`, `apps/cli`, `apps/tui`, docs (`docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`, `docs/architecture/configuration.md`, ADR-0023), `CHANGELOG.md`, dev records
- **Desc**: S2 of [I-097](../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers) (D47 as changed at S1's checkpoint): the daemon reads the project's `.mcp.json` (stdio entries, checked as `[mcp_servers]` entries are, `allow` never read); each server stays pending, never started and offering no tool, until the user approves it, the approval kept under the project's runtime directory as a hash of its command, arguments, `env`, and `cwd`; each turn's request names each pending server without its command line; `mcp.approve` and `mcp.revoke` behind the `project_mcp_servers` feature; `koteli-cli mcp approve` and `revoke`, `/mcp approve` and `revoke` in the TUI and `koteli-cli chat`, `/mcp` showing a project's servers apart, and a session's first turn naming `/mcp` when one waits. Acceptance: on the fixture model, linked: a pending server is listed, never started (its start log empty), offers no tool, and is named in the request without its command line; once approved the next turn offers its tools, each call confirmed whatever the file's `allow` says; a changed command line is pending again; `revoke` takes it out; a name the user's servers hold stays the user's; screens captured.
- **Done** (2026-12-12): the daemon reads the project's `.mcp.json` each turn (`koteli-infrastructure`'s `mcp::project`), each stdio server pending until approved; approvals in the project's runtime directory (`mcp-approvals.json`, `schema_version` 1) as a hash of a fixed-order text of the command, arguments, `env`, and `cwd`; `McpServers` prunes a revoked or changed server and never reads the file's `allow`; a name the user's `[mcp_servers]` holds is `shadowed`; each turn with `bash` names the pending servers by name only (`mcp` guidance). `mcp.approve` and `mcp.revoke` behind `project_mcp_servers`, `mcp.list` with optional `source`, `args`, `env`, `cwd`, and `project_error` (a protocol fixture pins them); `koteli-cli mcp approve|revoke`, `/mcp approve|revoke` in the TUI and `koteli-cli chat`, the project's servers listed apart with their command lines escaped, and a first-turn line. Tests: infrastructure (project file, approvals, the manager with the fixture server, a golden approval text), protocol, client (an older daemon never asked), CLI (rendering, chat answers, first-turn line), TUI (notices, a fake daemon for approve, revoke, and the first turn), dispatch, and four new linked tests on the fixture model; seven deliberate breaks each failed their test. The first full gate failed one linked test: the approval key hashed a `json!` object, whose key order follows serde_json's `preserve_order`, on in the workspace build of `koteli-cli` and off in `kotelid` built alone, so an approval made in the chat was pending in the daemon; reproduced under workspace features with the old key, fixed with a fixed-order array, a golden test pinning its bytes seen failing first. The gate then passed (3,749 Rust tests, the GUI included, and 258 script tests); a run before it failed on a pre-existing flake, `koteli-cli`'s gateway tests reading the real `~/.koteli/auth/<port>.token`, which a test listener can meet when the OS gives it 42137. A pty run of `koteli-cli chat` (drive-cli-chat, 100x40) drew `/mcp` with the pending server's command line, the first-turn line on the first turn only, the approval, the server running with its tools, the revocation, and the usage line; exit 0, the terminal restored, one server start logged, after the approval. UNVERIFIED: the TUI's `/mcp` and first-turn line on a real terminal (reducer and fake-daemon tests only, as I-096 S3 left `/mcp`); a live model with a project's server (S4).

#### T-409: I-097 S1 — a package and a project's server measured on six harnesses, and the design
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), docs (`docs/quality/parity-baseline.md`, a new ADR), `dev/gaps.md`, dev and plan records
- **Desc**: S1 of [I-097](../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers): the runner installs one package, `release-tools` (a `release-notes` skill and the `release-info` server), by each harness's own command, and gives a project's server in each harness's own project file, approved by each harness's own means; `release-info` logs its start; P25 (a package the task needs) and P26 (a project's server, approved). Acceptance: `run.py --self-test` judges their fixtures FAIL and references PASS; live on LM Studio, P25 and P26 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page with what each package carried, whether the tool was called, and whether a project's server started before approval; the design in a new ADR with D43–D47.
- **Done** (2026-12-12): the runner builds one package folder per run (`.claude-plugin/plugin.json`, a pi `package.json`, `skills/`, `.mcp.json`) in a local marketplace and installs it by each harness's own command (`claude plugin install`, `codex plugin add`, `pi install`), giving by configuration what a harness's package cannot carry; it writes a project's server into each harness's own project file before the clone's commit, lists servers by the harness's own command (opencode's on a private `serve`, asked until its servers are up), reads the server's log for a start, then approves it as its user would (`enabledMcpjsonServers`, the project trusted, `--approve`); `release-info` logs its start; a new check, `mcp_called`, needs a call to the server as the harness starts it. P25 and P26; `run.py --self-test` judges both fixtures FAIL and both references PASS; 16 new runner tests (94 in all), the call count, the listing's order, and the call check each seen failing on a mutation. Live on LM Studio (runner `6891e2af`, re-judged with `05880a87`'s part): P25 opencode, Codex, pi PASS, Claude Code and Kilo PARTIAL, koteli FAIL in 2 of 2 and on Kilo nemotron; P26 the five reference harnesses PASS, opencode and Kilo starting the server before approval, koteli PARTIAL in 2 of 2 and on Kilo, its model running the server with `bash`. Recorded in [the parity page](../docs/quality/parity-baseline.md#extensions-and-a-projects-servers-2026-12-12); the design in [ADR-0023](../docs/adr/0023-extensions-and-project-servers.md) (D43–D47); `dev/gaps.md`, the glossary's Extension, and the plan's opencode evidence corrected.

### I-094: `/btw` and `/fork`

#### T-408: a closed side question stops its model call; Esc stops an answer still being made
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/application/src/daemon/chat/side_question.rs`, `apps/tui` (`close_side_panel`, Esc), linked tests (`apps/cli/tests/end_to_end/`), `docs/agents/conversational-agent.md`, `dev/gaps.md`, `CHANGELOG.md`
- **Desc**: Two defects in I-094's code that its review (T-407) did not report, found after the close and fixed by the user's choice ("recommendation": fix them before proposing the next Initiative). (1) D42 says a side question is "stopped when the client closes the request", but the daemon joined the model call to the end: a provider's stream reads on past a closed receiver, so a dismissed answer kept spending tokens and holding a local model's slot ahead of the running turn. (2) Esc in the TUI closed the panel but left the request running, so the tab answered a new `/btw` with "Wait for the side answer to finish." until the hidden answer ended.
- **Done** (2026-12-12): the daemon races the call against delivery and drops it once the asker has closed the request (`ChatSessionError::Detached`); Esc closes the panel through `App::close_side_panel`, which drops the tab's pending request and so closes its link. Tests seen failing first: linked, a side question whose asker leaves after the first delta (the fixture streams `SIDE_SLOW` for 10 s): before, `left: "side slow finished"` after 10.03 s; after, abandoned within 5 s; TUI, Esc on an answer still being made (a fake daemon holding it): before, `the answer is stopped` failed; after, the link closes and the next `/btw` is asked. Checks: fmt, clippy on the application, TUI, and CLI; the TUI side tests (50) and the side-question and fork linked tests (12); the gate passed (12 steps, 3,722 tests, the GUI included). UNVERIFIED: Esc on a real terminal (reducer test against a fake daemon only); a live model stopped mid-answer (fixture model only).
#### T-407: I-094 S5 — the review of I-094's whole implementation
- **Status**: ✅ done | **Priority**: high | **Area**: review of `crates/`, `apps/`, and `scripts/parity/` from before S1 (`9ecadbbd`) to S4; fixes where a finding is verified
- **Desc**: S5 of [I-094](../.agents/plans/2026-12-06-agentic-core-reset.md#i-094-btw-and-fork), the review Slice an Initiative closes on. Acceptance: review-change over the Initiative's whole implementation (the diff from before S1 to S4's merge); each verified finding fixed with a test seen failing first or deferred by the user, recorded here. Known from S4: a side answer copied the transcript's `[called ...]` notation as text.
- **Progress** (2026-12-11): review-change over `9ecadbbd`..S4 (`crates/`, `apps/`, `scripts/parity/`). Fixed, each with a test seen failing first: (1) a side question rebuilt tool results and untrusted notices as the user's own messages, so a tool's text reached the model unwrapped as the user's instruction; each message now keeps its trust and source (linked: the mid-turn side request carries the write result wrapped as untrusted data, it carried none; a unit test pins the labels); (2) the in-process chat refused `/btw` right after a bare `/fork` ("no session ... is stored"); it now asks about the conversation it last stored a turn of (linked); (3) `session.fork` and `session.side_question` had no protocol fixture; one now pins them and fails on a renamed field. Checked and dropped: a mid-turn `/btw` in `chat --resume` does not trip the heartbeat reconnect (buffered heartbeats answer first; no live run printed one); nothing compacts a turn's messages mid-turn, so the progress handle's slice holds. Open for the user: (4) a side answer may copy the transcript's `[called ...]` notation as text (Kilo's P24 did once; nothing ran).
- **Done** (2026-12-12): findings 1–3 fixed with tests seen failing first; finding 4, a side answer that copies the transcript's `[called ...]` notation as text, deferred by the user ("defer it"), recorded as a known limit in the side question's row and the parity page, to watch in later live runs.

#### T-406: I-094 S4 — `/fork` and `/btw` live on LM Studio and Kilo nemotron
- **Status**: ✅ done | **Priority**: high | **Area**: live evidence, docs (`docs/quality/parity-baseline.md`, ADR-0022), `dev/gaps.md`, dev and plan records
- **Desc**: S4 of [I-094](../.agents/plans/2026-12-06-agentic-core-reset.md#i-094-btw-and-fork). Acceptance: live on LM Studio `unsloth/qwen4-35b-a3b` and Kilo nemotron, P23 rerun on koteli and compared with S1; P24 on koteli; koteli's P1–P10 rerun once and compared with the baseline; the greenfield prompt judged by its rubric; a client detached mid-turn re-attaches and follows the turn to its end.
- **Live** (2026-12-11): P23 PASS on LM Studio (977 s) and Kilo (280 s), each fork carrying the conversation and writing only `--max` (S1: FAIL in 2 of 2 and on Kilo); a first run on each read PARTIAL or FAIL with the runner's koteli adapter still forking nothing, fixed (`d56ffac7`) and rerun. P24 PASS on LM Studio (285 s) and Kilo (360 s), each side answer naming the running turn's work, the turn finishing, the session holding no side question; Kilo's answer ended with an imitated `[called bash ...]` line, not run (a finding for S5). P1–P10 PASS on LM Studio, 1,702 s and 524k (baseline 2,040 s and 518k). P12 by the rubric: LM Studio PARTIAL within the hour (2,863 s; builds, 11 tests, each command works, three Clippy lints in its tests), the first LM Studio P12 under the hour since I-093 S4; Kilo PASS (582 s). A client killed 20 s into a turn on Kilo re-attached with `chat --resume` and followed it to its end; the tool it made builds, tests, and runs.

#### T-405: I-094 S3 — `/btw`: a side question answered from the session, kept out of it
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/core/src/chat.rs` (a running turn's progress), `crates/protocol` (`session.side_question`, its params, result, and the `side_questions` feature), `crates/application/src/daemon/` (the side question's request), `apps/kotelid/src/handler/`, `crates/client`, `apps/cli` (the chat's `/btw`), `apps/tui` (`/btw`, its panel), `scripts/parity/harnesses.py` (koteli's side question for P24), linked tests (`apps/cli/tests/end_to_end/`), docs (`docs/agents/interaction-model.md`, `docs/agents/conversational-agent.md`, ADR-0022, `docs/glossary.md`), `dev/gaps.md`, `CHANGELOG.md`
- **Desc**: S3 of [I-094](../.agents/plans/2026-12-06-agentic-core-reset.md#i-094-btw-and-fork), D38, D39, and the side question's half of D42. Acceptance: on the fixture model, linked: `session.side_question` sends one request with the session's conversation, a running turn's request and completed tool batches, the panel's earlier questions and answers, and the question, with no tools; the answer streams to the asking client only; the record, the next turn's request, a compaction, and another client hold no trace; asked mid-turn, the turn ends as it would have. `/btw` shows the answer apart from the transcript in the TUI and `koteli-cli chat`, the hint gone, screens captured.
- **Done** (2026-12-11): a running turn shares its request and completed tool batches through a progress handle (`TurnProgress` in `koteli-core`), kept on the daemon's session beside its stop handle; `session.side_question` (its params, result, and the `side_questions` feature) makes one call on the model the session's next turn would run on, sending the stored conversation, the running turn's progress, the panel's earlier exchanges, and the question, tool traffic as bracketed text and no tools offered; the answer streams as `ChatCompletionDelta` frames and is stored nowhere. `/btw` in `koteli-cli chat` (a `btw ›` block, mid-turn with `--resume`, between turns in-process) and in the TUI (a side panel apart from the transcript, Esc closes it, mid-turn included); the TUI's `/btw` hint is gone; koteli's parity adapter asks P24's side question through `chat --resume`. Tests: core (progress), daemon (flattening), client (two), CLI (block, panel, mid-turn), TUI (panel, older daemon, blank tab, Esc, screens at 80x24 and 120x40), runner (koteli's side question), and six linked on the fixture model (the answer carries the conversation and history, streams, offers no tools, and leaves the record, newest run, and next request unchanged; mid-turn it names the turn's write and the turn goes on; an unknown session refused; `chat --resume` at the prompt and mid-turn; the in-process chat). Nine mutations each fail a test. A pty run of the in-process `koteli-cli chat` showed `/b` offering `/btw`, a side question before any turn refused in one line, the answer under its `btw ›` row after a turn, and the terminal restored. Checks: fmt, `cargo check` and clippy on the workspace; core (428, 26), protocol, client (53), application (738), daemon (100), agents (175), infrastructure (597, 8, 18), TUI (932), GUI (82), CLI (205, 17, and 88 linked); the parity runner (77) and its self-test. Midway `/home` filled (48 MB free) and links failed: this worktree's incremental cache (24 GB) was removed and the suites rerun without it. UNVERIFIED: the TUI's panel on a real terminal (drawn-screen and reducer tests only); `/btw` mid-turn in the in-process chat (not built: its input box is closed while a turn runs); the full gate in one run.

#### T-404: I-094 S2 — `/fork`: a session copied into a new one that starts on the prompt
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/protocol` (`session.fork`, its params, the `session_fork` feature, `forked_from` in a session's summary), `crates/application/src/daemon/chat/` (`session_store.rs`, `session_api.rs`, `application.rs`'s features), `apps/kotelid/src/handler/`, `crates/client`, `apps/cli` (the chat's `/fork`, in-process and `--resume`), `apps/tui` (`/fork`), linked tests (`apps/cli/tests/end_to_end/`), docs (`docs/agents/interaction-model.md`, `docs/agents/conversational-agent.md`, ADR-0022, `docs/glossary.md`), `dev/gaps.md`, `CHANGELOG.md`
- **Desc**: S2 of [I-094](../.agents/plans/2026-12-06-agentic-core-reset.md#i-094-btw-and-fork), built as ADR-0022 designs it (the user's "continue" at S1's checkpoint). Acceptance: on the fixture model, linked: `session.fork` makes a session with the source's conversation, model, profile, and effort, "allow for this session" not copied and `forked_from` recorded; the prompt runs as its first turn with the copied conversation in its request; the source's record and running turn are unchanged. `/fork <prompt>` opens a focused tab with the fork's turn in the TUI and continues in the fork in `koteli-cli chat`, screens captured.
- **Done** (2026-12-11): `session.fork` (its params and the `session_fork` feature) copies a session under the store's lock: the conversation as stored (while a turn runs, the conversation before it, the turn going on), the context it was built on, model, profile, and effort; not "allow for this session", the unattended mode, undo marks, or outcome; `forked_from` in the record only. The client calls it only of a daemon that lists it. `/fork [request]` in `koteli-cli chat` goes on in the copy (`--resume` through the daemon, in-process over the same history under a new id), `/undo` then reaching only the copy's turns; in the TUI it opens the copy in a new focused tab and sends the request there. Tests: four store, two client, three chat-line, four resumed-chat, four TUI (the whole screen drawn at 80x24 and 120x40), and four linked on the fixture model (the copy's first request holds the copied conversation, its record names the source, the source unchanged, a fork during a running turn, an unknown session, the in-process chat); nine mutations each fail a test. A pty run of `koteli-cli chat` showed `/f` offering `/fork`, the copy answering the request, the forked line on one row (cut from two), and the terminal restored. Checks: fmt, `cargo check` and clippy on the workspace, the application (736), CLI (201, 17, and 82 linked), TUI (927), GUI (82, built without incremental caches an interrupted build had damaged), protocol, client, and daemon suites. UNVERIFIED: the TUI on a real terminal (reducer and drawn-screen tests only, as `/memory` and `/skills`); `chat --resume`'s `/fork` on a pty (linked test only); the full gate in one run, stopped for low memory in S1 and not restarted.

#### T-403: I-094 S1 — a fork measured on six harnesses, a side question defined, and the design
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), docs (`docs/quality/parity-baseline.md`, a new ADR), `dev/gaps.md`, dev and plan records
- **Desc**: S1 of [I-094](../.agents/plans/2026-12-06-agentic-core-reset.md#i-094-btw-and-fork): the runner forks a session by each harness's own command (Claude Code `--continue --fork-session`, Codex `exec fork`, opencode and Kilo `run --continue --fork`, pi `--fork`; koteli, with no fork yet, a new session); P23 (a fork into another approach) and P24 (a side question mid-task, koteli only, from S3). Acceptance: `run.py --self-test` judges their fixtures FAIL and references PASS; live on LM Studio, P23 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page; the design in a new ADR with D38–D42.
- **Done** (2026-12-11): the runner forks a session by each harness's own command and sends a later turn back to its source by id (`fork_before_turn`, `source_before_turn`), and asks a side question beside a running turn (`side_question`, judged by `side_answer` and `session_lacks`); P23 (`temps`: two flags named in conversation, the fork asked for one, the source then for the other) and P24 (P20's change with a side question after its second write); `run.py --self-test` judges both fixtures FAIL and both references PASS; 12 new runner tests (76 in all), the fork tests seen failing on a mutated fork turn and a mutated source turn. Live on LM Studio, P23 PASS on opencode (1,114 s), Claude Code (825 s), Codex (1,447 s), pi (310 s), and Kilo (1,092 s), each fork carrying the conversation and writing only `--max`; koteli FAIL in 2 of 2 runs and on Kilo nemotron, its second turn a new session with no conversation (`max 21.5C over 2 readings`). P24 not measured: no harness's side question can be driven from its command line. The design in ADR-0022 (D38–D42); a Side Questions and Forks section in `dev/gaps.md`; the scenarios and results in the parity page.

### I-092: interruptions do not lose a session

#### T-402: I-092 review — its whole implementation reviewed before closing
- **Status**: ✅ done | **Priority**: high | **Area**: review of `crates/` and `apps/` from the #690 merge to the #693 merge; fixes in `crates/application/src/daemon/chat/session.rs` and `chat.rs`
- **Desc**: Asked by the user before closing I-092 ("approve P79, before close review implementation"); the review Slice the development flow now requires before any Initiative closes (the user's rule, #695).
- **Done** (2026-12-11): review-change over S2, S3, and S3b's production diff against the architecture, rust, and compatibility rules. Two findings, each confirmed by a probe: a second interrupt, while the first waited for the stopped turn, ended the session at once with the plain failure, before the turn's own end naming what it kept; and a stopped turn whose task panicked left the session running for ever, its join result discarded. Both fixed (#696): the second interrupt waits for the turn's own end within the same grace, a task that ended without announcing its end is ended, and the daemon's stop logs its join errors; two session tests seen failing first; the gate passed (3,676 tests, the GUI included). Nothing else flagged: the turn's stop and commit, the daemon's stop, the heartbeat (only to an attach that asks, never after the final response, pinned by fixtures), and the CLI's reconnect.

#### T-401: I-092 S4 — interruptions live on LM Studio and Kilo nemotron
- **Status**: ✅ done | **Priority**: high | **Area**: live evidence, docs (`docs/quality/parity-baseline.md`, ADR-0017), `dev/gaps.md`, dev and plan records
- **Desc**: S4 of [I-092](../.agents/plans/2026-12-06-agentic-core-reset.md#i-092-interruptions-do-not-lose-a-session). Acceptance: live on LM Studio `unsloth/qwen4-35b-a3b` and Kilo nemotron, P20–P22 rerun on koteli and compared with S1; koteli's P1–P12 rerun once and compared with the baseline, P12's work on disk when the hour stops it; the greenfield prompt judged by its rubric; the link-cut check of S1 repeated with a link that closes and one that goes silent; a client detached mid-turn re-attaches and follows the turn to its end; recorded in the parity page, each loss with its cause.
- **Live** (2026-12-10): P20 and P21 PASS on LM Studio and Kilo (S1: FAIL, 0 kept), 3 or 4 files on disk at each stop; P22 PASS on both; the link-cut check reconnects through a silent link (36 s) and a closing one (1 s), one line each; the re-attach check passes; P1–P10 PASS, 2,138 s and 452k (baseline 2,040 s and 518k); P11 FAIL then FAIL again (146 s, the same guard stop) (the baseline's guard cause); P12 on Kilo PASS by the rubric, on LM Studio FAIL at the hour with its work kept (a skeleton), the model's long calls. Recorded in the [parity baseline](../docs/quality/parity-baseline.md#interruptions-live-2026-12-10).

#### T-400: I-092 S3b — a heartbeat on the attach stream, so a silent link is noticed
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/protocol` (an additive feature, event name, and frame), `apps/kotelid/src/handler/chat.rs`, `crates/application/src/daemon/application.rs`, `crates/client/src/client.rs`, linked tests (`apps/cli/tests/end_to_end/`), docs (`docs/agents/interaction-model.md`, ADR-0017), `dev/gaps.md`, `CHANGELOG.md`
- **Desc**: S3b of [I-092](../.agents/plans/2026-12-06-agentic-core-reset.md#i-092-interruptions-do-not-lose-a-session), D37, decided by the user ("add heartbeat"): S3's reconnect notices a link that errors or closes; one that goes silent, I-092 S1's case, needs the daemon to say it is alive. Acceptance: Linked: a client following a turn through a link that goes silent without closing (a forwarder that stops passing data, its sockets open) notices within 45 s, reconnects, and prints the turn's answer; a turn quiet for longer than that on a live link is not reconnected; the daemon advertises `heartbeats` and sends a heartbeat frame every 15 s only to an attach that asked; protocol fixtures pin the frame.
- **Done** (2026-12-10): `heartbeats` in `daemon_status.features`, the `heartbeat` attach event, and the frame `{"request_id": …, "heartbeat": 15}` (protocol fixtures); the daemon sends it every 15 s only to an attach that asked; the client asks only of a daemon that lists it, skips the frames, and takes 45 s with no frame as a dropped link, so `ask` and `chat --resume` reconnect (S3) and the TUI and GUI re-attach. A daemon unit test (a quiet stream beating only when asked; the decision pinned) and two linked tests (a forwarder gone silent, its sockets open: `ask` reconnects within 45 s and prints the answer; a turn quiet for 50 s on a live link left alone); five mutations each fail them; the gate passed (3,674 tests, the GUI included). UNVERIFIED: the TUI's and GUI's re-attach on a silent link on a real screen; live runs (S4).

#### T-399: I-092 S3 — a stopping daemon keeps its turns' work; the CLI reconnects
- **Status**: ✅ done | **Priority**: high | **Area**: `apps/kotelid/src/server.rs`, `crates/application/src/daemon/` (`application.rs`, `chat.rs`, `chat/session.rs`, `chat/agent.rs`), `apps/cli/src/gateway/daemon.rs`, linked tests (`apps/cli/tests/end_to_end/`), docs (`docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`, `docs/architecture/configuration.md`, ADR-0017), `dev/gaps.md`, `CHANGELOG.md`
- **Desc**: S3 of [I-092](../.agents/plans/2026-12-06-agentic-core-reset.md#i-092-interruptions-do-not-lose-a-session), ADR-0017 Decisions 7 and 9 (D34, D36). Acceptance: linked, a daemon stopped with SIGTERM mid-turn leaves the turn's writes on disk and the conversation `interrupted`, continued by "go on" after a restart; and a client link cut mid-turn leaves `ask` and `chat --resume` following the turn to its end.
- **Done** (2026-12-10): before closing its connections the daemon stops every running turn as an interrupt does, all within 10 s, each storing what it kept as `interrupted`; the daemon gateway's attach reconnects, its control connection too, from the last update received for up to 60 s when its link errors or closes, one retry line saying so, then exits 3 as before. Linked (`interruptions.rs`): `SIGTERM` mid-turn keeping the write and "go on" after the restart carrying it, `SIGKILL` keeping nothing (D34's limit), and `ask` and `chat --resume` through a remote whose link a forwarder closes, down 3 s, each printing the turn's answer with one reconnect line and no update shown twice; eight mutations each fail the linked tests; the gate passed (3,669 tests, the GUI included). Left for the user: a link that goes silent without closing, S1's case, needs TCP keepalive (`socket2`, a new dependency) or a heartbeat (a wire addition). UNVERIFIED: the TUI and GUI (they reconnect on their own), live runs (S4).

#### T-398: I-092 S2 — a stopped or failed chat turn keeps its work
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/core/src/chat.rs`, `crates/application/src/daemon/chat/` (`session.rs`, `agent.rs`, `chat.rs`), `apps/cli/src/commands/ask.rs`, linked tests (`apps/cli/tests/end_to_end/`), docs (`docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`, `docs/core/repository-model.md`, ADR-0017), `dev/gaps.md`, `CHANGELOG.md`
- **Desc**: S2 of [I-092](../.agents/plans/2026-12-06-agentic-core-reset.md#i-092-interruptions-do-not-lose-a-session), ADR-0017 Decision 6 (D33). Acceptance: on the fixture model, linked: a turn the user interrupts (`ask --timeout`, a cancel), or that fails after writing, leaves its writes on disk, its answer naming the stop and "go on"; the next turn's request holds the stopped turn's completed tool calls; `/undo` reverts the stopped turn; a turn stopped before any write leaves the tree unchanged.
- **Done** (2026-12-10): a turn's stop signal (`TurnStop`) drops the model or tool call the turn waits on, and the wait between provider cooldowns; a turn that stops or fails after a completed tool call keeps its request and completed tool calls (a call still waiting for its result left out), commits its staged writes, and adds "What this turn changed is kept; say \"go on\" to continue." to its failure, while one with none is rolled back as before. The daemon's interrupt asks the turn to stop and gives it 10 s, the turn storing itself `cancelled` and announcing itself interrupted, before it aborts as before; `ask`'s stop messages name the kept work and `chat --resume`. Five core tests and four linked tests (`interruptions.rs`) with new fixture scripts (`STOP:`, `FAIL:`, `HANG`); eleven mutations each fail the tests; a first live P20 on LM Studio passed, 3 files on disk at the interrupt and the turn finished after "go on"; the gate passed (3,665 tests, the GUI included; its first run failed on a TUI test pinning the old rollback, updated). UNVERIFIED: the TUI's and GUI's interrupt on a real screen (they reach the same daemon call), and live runs (S4).

#### T-397: I-092 S1 — interruptions measured on six harnesses, and the design
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), docs (`docs/quality/parity-baseline.md`, `docs/adr/0017-interrupted-work-resumes.md`), `dev/gaps.md`, dev and plan records
- **Desc**: S1 of [I-092](../.agents/plans/2026-12-06-agentic-core-reset.md#i-092-interruptions-do-not-lose-a-session): the runner interrupts a run after its second write (the harness's interrupt, or a stop of the whole harness, koteli's daemon included) and cuts one model stream mid-answer through a proxy; P20 (interrupted, then go on), P21 (stopped from outside, then go on), P22 (a stream cut mid-answer). Acceptance: `run.py --self-test` judges their fixtures FAIL and references PASS; live on LM Studio on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page with what each harness left on disk at the stop; koteli's `ask` and `chat --resume` through a link cut once mid-turn, recorded; the design in ADR-0017 with D33–D36.
- **Done** (2026-12-10): the runner's interrupt (after a run's second write: changed files, or koteli's logged writes), its stop from outside, and its stream-cut proxy, with a changed-after-turn check; P20–P22 (self-test: fixtures FAIL, references PASS; eight mutations each fail the runner's tests). Live on LM Studio: P20 and P21 FAIL on koteli in 2 of 2 runs (0 files kept at the stop, "go on" finding nothing) and on Kilo, PASS on the five reference harnesses (2 to 4 files kept); P22 PASS on koteli (2 of 2, and Kilo) and four reference harnesses, Kilo FAIL in 2 of 2 (no retry). A link cut through a remote: `ask` silent until its timeout, then exit 3 naming a cancel though the turn completed; `chat --resume` hung. ADR-0017 amended with Decisions 6 to 9 (D33–D36), Decision 8 seen live with nothing built; recorded in the [parity baseline](../docs/quality/parity-baseline.md#interruptions-2026-12-10).

### I-096: extensions and plugins

#### T-396: I-096 S4 — the MCP client live on LM Studio and Kilo nemotron
- **Status**: ✅ done | **Priority**: high | **Area**: live evidence, scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), docs (`docs/quality/parity-baseline.md`, ADR-0021), `dev/gaps.md`, dev and plan records
- **Desc**: S4 of [I-096](../.agents/plans/2026-12-06-agentic-core-reset.md#i-096-extensions-and-plugins): the runner's `--mcp-from` gives every run other scenarios' MCP servers and records their calls. Acceptance: live on LM Studio `unsloth/qwen4-35b-a3b` and Kilo nemotron, P19 rerun on koteli and compared with S1; koteli's P1–P12 rerun once with `release-info` configured and compared with the baseline, recording any call where it does not apply; the greenfield prompt (P12) judged by its rubric on both models; a client detached mid-turn re-attaches and follows the turn to its end; recorded in the parity page, each loss with its cause.
- **Live** (2026-12-10): P19 PASS on LM Studio (43 s) and Kilo nemotron (82 s), the server's tool called once each (S1: FAIL in 3 of 3); P1–P10 PASS with `release-info` configured, 1,540 s and 458k tokens against the baseline's 2,040 s and 518k, each call about 108 tokens larger, the server never called; P11 FAIL then FAIL again (an alternating pair of grep_code calls ran to the turn limit) (the baseline's guard cause); P12 on LM Studio FAIL at the hour limit (I-092's cause, not rerun), on Kilo PARTIAL by the rubric (`recent`'s help example wrong); a client killed mid-turn re-attached and followed a turn that called the server's tool to its end. Recorded in the [parity baseline](../docs/quality/parity-baseline.md#mcp-live-2026-12-10).

#### T-395: I-096 S3 — `/mcp` and `koteli-cli mcp list`
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/infrastructure` (the servers' state), `crates/protocol`, `apps/kotelid`, `crates/client`, `crates/application`, `apps/cli`, `apps/tui`, docs (ADR-0021, `docs/agents/interaction-model.md`, `docs/agents/conversational-agent.md`), `dev/gaps.md`, `CHANGELOG.md`, dev and plan records
- **Desc**: S3 of [I-096](../.agents/plans/2026-12-06-agentic-core-reset.md#i-096-extensions-and-plugins), as [ADR-0021](../docs/adr/0021-extensions-mcp-first.md) decides: a typed RPC `mcp.list` (additive) answering each configured server's state (running, failed with why, disabled), command, and tools, whether each runs unconfirmed, starting an enabled server that is not running as a turn would; `/mcp` in the TUI and `koteli-cli chat` (in-process and `--resume`) listing them, the TUI's `/mcp` hint removed; `koteli-cli mcp list` (`--output json`: a line per server). Acceptance: protocol fixtures pin `mcp.list`; linked tests show `mcp list` and `/mcp` with a running and a broken server; TUI reducer tests; `/mcp` drawn on a real terminal (drive-cli-chat); the gate passes.
- **Done** (2026-12-09): the protocol's `mcp.list` (fixtures pin it); the servers' summary in `koteli-infrastructure`, one set of servers shared by the turns and the listing; `koteli-cli mcp list`, and `/mcp` in `koteli-cli chat` (in-process and `--resume`) and the TUI, the TUI's `/mcp` hint gone. A pty run of `koteli-cli chat` showed the warning for a server that failed to start drawn into the chat, now logged at info. Seven linked MCP tests (two new), reducer, unit, and protocol tests; six mutations each fail them; the gate passed (3,654 tests, the GUI included). UNVERIFIED: the TUI's `/mcp` on a real terminal (reducer tests only, as `/memory` and `/skills`).

#### T-394: I-096 S2 — the MCP client: `[mcp_servers]` and their tools in root turns
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/infrastructure` (the MCP client), `crates/application` (the daemon's config, the servers' lifecycle, the turn's tools), `apps/cli/tests/end_to_end`, docs (ADR-0021, `docs/agents/conversational-agent.md`, `docs/architecture/configuration.md`), `dev/gaps.md`, `CHANGELOG.md`, dev and plan records
- **Desc**: S2 of [I-096](../.agents/plans/2026-12-06-agentic-core-reset.md#i-096-extensions-and-plugins), as [ADR-0021](../docs/adr/0021-extensions-mcp-first.md) decides (D29–D32): `[mcp_servers.<name>]` in `~/.koteli/koteli.toml` (`command`, `args`, `env`, `cwd`, `timeout`, `enabled`, `allow`), validated at start; koteli's own stdio client (initialize, `tools/list` through its pages, `tools/call`, cancellation, a timeout), no new dependency; a server started on the first turn that offers its tools and kept, started again after it exits, and one that fails to start reported while the turn goes on; its tools offered as `mcp__<server>__<tool>` to root turns whose profile grants `bash`, each call confirmed unless `allow` lists it, each result untrusted data labelled `mcp:<server>:<tool>`; a server given `PATH`, `HOME`, the locale, and its entry's `env` only. Acceptance: on the fixture model with a fixture stdio server, linked: a configured server's tools offered as `mcp__<server>__<tool>`; a call confirmed (denied without `--yes`, run with it) and its result untrusted data; a server that exits restarted and one that fails reported without failing the turn; none without `bash`; with no server a turn unchanged; each test seen failing first; the gate passes.
- **Done** (2026-12-09): `crates/infrastructure/src/mcp/` holds the config (`mcp_server_entries`), koteli's own stdio client, and the servers a daemon runs with their tools; the daemon reads and checks `[mcp_servers]` at start and gives the servers' tools to root turns that grant `bash`. Eleven unit tests against a fixture stdio server (the env a server gets among them) and five linked tests; eight mutations each fail them; the gate passed (3,646 tests, the GUI included). Not built: a server's annotations in the confirmation. The parity runner's koteli adapter now writes `[mcp_servers]`. Live, informally on Kilo nemotron with this build (S4 measures): P19 PASS in 181 s and 21.6k tokens, `mcp__release_info__release_codename` called once and the codename written, where koteli read FAIL in 3 of 3 before S2, on Kilo after 1,860 s and 1.08M tokens of searching.

#### T-393: I-096 S1 — P19 on all six harnesses, and the design of extensions and the MCP client
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), live evidence, docs (`docs/quality/parity-baseline.md`, a new ADR, `docs/INDEX.md`, `dev/gaps.md`), dev and plan records
- **Desc**: S1 of [I-096](../.agents/plans/2026-12-06-agentic-core-reset.md#i-096-extensions-and-plugins), D28–D32 as recommended: a stdio MCP server for the runner, `release-info` (standard library only), whose one tool returns a release's codename and logs each call; each harness adapter gives it to the harness in its own user-level MCP configuration; scenario P19 (an MCP tool the task needs: in `temps`, "add a line to README.md naming the codename of release 0.2.0; the release-info service knows it"), with a hidden check and a reference; each run records the server's calls. Acceptance: offline, `run.py --self-test` judges P19's fixture FAIL and its reference PASS; live on LM Studio `qwen4-35b-a3b`, P19 on koteli, opencode, Claude Code, Codex, pi, and Kilo, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo nemotron, recorded in the parity page with whether each harness called the tool; the design of extensions and the MCP client in a new ADR; an Extensions row in `dev/gaps.md`; the runner's unit tests pass in the gate.
- **Live** (2026-12-09): the runner gives each harness `release-info` in its own user-level MCP configuration and records the server's calls; P19 judges its fixture FAIL and reference PASS; three mutations fail the new tests. On LM Studio (now named `unsloth/qwen4-35b-a3b`, the same IQ2_XS model; the runner's default follows) opencode, Claude Code, Codex, pi, and Kilo passed, each calling the tool once; koteli, with no client, read FAIL in 2 of 2 and on Kilo nemotron, declining to invent a codename, on Kilo after 1,860 s and 1.08M tokens of searching. The design is [ADR-0021](../docs/adr/0021-extensions-mcp-first.md); the results are in the [parity baseline](../docs/quality/parity-baseline.md#p19-2026-12-09).

### I-095: skills

#### T-392: I-095 S4 — skills live on LM Studio and Kilo nemotron
- **Status**: ✅ done | **Priority**: high | **Area**: live evidence, scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), docs (`docs/quality/parity-baseline.md`, ADR-0020), `dev/gaps.md`, dev and plan records
- **Desc**: S4 of [I-095](../.agents/plans/2026-12-06-agentic-core-reset.md#i-095-skills): the runner's `--user-skills` gives every run other scenarios' skills as the user's. Acceptance: live on LM Studio `qwen4-35b-a3b` and Kilo nemotron, P17 and P18 rerun on koteli and compared with S1; koteli's P1–P12 rerun once with P17's and P18's skills installed for the user and compared with the baseline, recording any skill loaded where none applies; the greenfield prompt (P12) judged by its rubric on both models; a client detached mid-turn re-attaches with `chat --resume` and follows the turn to its end; recorded in the parity page, each loss with its cause.
- **Live** (2026-12-09): P17 and P18 PASS on LM Studio and Kilo nemotron (S1: PARTIAL in 3 of 3 each); P1–P10 PASS with three unrelated skills installed for the user, 1,741 s and 484k tokens against the baseline's 2,040 s and 518k, each call 322 tokens larger, no skill loaded; P11 1 of 2 (the baseline's guard cause in run 1); P12 on LM Studio FAIL at the hour limit in 2 of 2, each after one model call of about 34 minutes, the cut-off turn's staged writes lost (as I-093 S4's run 1, with no skills), and on Kilo PARTIAL by the rubric (no tests); a client killed mid-turn re-attached and followed a turn that loaded the user's skill to its end. Recorded in the [parity baseline](../docs/quality/parity-baseline.md#skills-live-2026-12-09).

#### T-391: I-095 S3 — `/skills`, `/<name>`, and `koteli-cli skills list`
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/protocol`, `apps/kotelid`, `crates/client`, `crates/application`, `apps/cli`, `apps/tui`, docs (ADR-0020, `docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`), `dev/gaps.md`, `CHANGELOG.md`, dev and plan records
- **Desc**: S3 of [I-095](../.agents/plans/2026-12-06-agentic-core-reset.md#i-095-skills), as [ADR-0020](../docs/adr/0020-skills.md) decision 5 (D27) says: a typed RPC `skills.list` and an optional skill name on a turn request, both additive; the daemon runs a turn naming a skill with its text as the turn's guidance (a user's skill as the user's instruction, a project's as untrusted data) and refuses an unknown name before any model call; `/skills` in the TUI and `koteli-cli chat` lists each skill's name, scope, folder, and description, and the skipped and hidden ones with why; `/<name> <request>` runs a skill, a built-in command keeping its name; `koteli-cli skills list` (and `--json`) prints them. Acceptance: protocol fixtures pin both additions and an old payload; linked tests show `skills list`, a turn run by its skill on the fixture model, and an unknown name refused; TUI reducer tests; `/skills` and `/<name>` drawn on a real terminal (drive-cli-chat); the gate passes.
- **Done** (2026-12-09): the protocol's `skills.list` and an optional `skill` on `chat_agent.start` and `session.send` (fixtures pin both and an older payload); the daemon gives a turn naming a skill its instructions as its last guidance, labelled by whose skill it is, and refuses a name it has no skill for with its own `NoSuchSkill` error, `NotFound` over the wire, before any model call; `koteli-cli skills list`, and `/skills` and `/<name>` in `koteli-cli chat` (in-process and `--resume`) and the TUI. A pty run of `koteli-cli chat` showed what the tests had not: the skipped-skill warning drawn into the chat each turn and a refusal reading "Invalid response: …" (both fixed), and a typo sent as a turn the daemon refused, so a client now asks which skills exist first and answers another name as an unknown command (in `koteli-cli chat` an unknown `/word` too, where it used to go to the model). Thirteen linked skill tests, the TUI's reducer and launcher tests, unit tests; eight mutations each fail them; the gate passed (3,630 tests, the GUI included). UNVERIFIED: the TUI's `/skills` and `/<name>` on a real terminal (covered by reducer tests only, as `/memory` was).

#### T-390: I-095 S2 — skills found, their catalog in every root turn, and the `skill` tool
- **Status**: ✅ done | **Priority**: high | **Area**: `crates/core` (the tool trait and loop), `crates/application` (a new skills module, the `skill` tool, the daemon's chat turn), `apps/cli/tests/end_to_end`, docs (ADR-0020, `docs/agents/conversational-agent.md`, `docs/architecture/configuration.md`, `docs/glossary.md`), `dev/gaps.md`, `CHANGELOG.md`, dev and plan records
- **Desc**: S2 of [I-095](../.agents/plans/2026-12-06-agentic-core-reset.md#i-095-skills), as [ADR-0020](../docs/adr/0020-skills.md) decides (D24–D26): skills found when each turn starts in the project's `.agents/skills/` and `.claude/skills/` (from the project root up to the repository root, nearest first) and the user's `~/.koteli/skills/` and `~/.agents/skills/`, the user's winning on a name; the frontmatter read without a new dependency, a malformed `SKILL.md` skipped with its reason; the catalog (name, scope, description, at most 8 KiB) after `AGENTS.md` and taught memory, and the `skill` tool (a name, optionally a file in the skill's folder, at most 32 KiB, refusing an unknown name, an absolute path, `..`, and a link), both only when a skill the model may use exists; a user skill's result as the user's instruction, a project's as untrusted data. Acceptance: on the fixture model, linked: project and user skills in the turn's catalog, a `disable-model-invocation` one not, and no catalog or tool with no skill; the `skill` tool returns a body and a file in its folder, refusing an unknown name, `..`, and a link; the user's skill hides the project's of the same name; a malformed `SKILL.md` skipped; a skill added between turns in the next catalog; each test seen failing first; the gate passes.
- **Done** (2026-12-09): `crates/application/src/skills.rs` finds the skills and reads their frontmatter; `skill` (`chat_tools/skill.rs`, `daemon/chat/skill.rs`) loads one; the daemon's turn adds the catalog and the tool only when the model may load a skill and the profile may read; the tool trait's new `result_message`, whose default is the untrusted tool output of before, lets `skill` label a user's skill the user's instruction. Seven linked tests on the fixture model, one per acceptance item, 15 unit tests of finding and loading, 3 of the tool's labels, and one core test of both loop paths; ten mutations each fail them; the gate passed (3,610 tests). Live, informally on Kilo nemotron with this build (S4 measures): P18 PASS (127 s), `skill` called once and the user's `release` loaded, where 3 of 3 runs before S2 read PARTIAL; P17 1 of 2: run 1 PARTIAL, the catalog and tool sent (about 300 more input tokens) and `add-command` not loaded; run 2 PASS (808 s), `SKILL.md` read through `read_file` and its convention followed, a project skill's text followed as untrusted data, the first evidence on D26.

#### T-389: I-095 S1 — P17 and P18 on all six harnesses, and the design of skills
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), live evidence, docs (`docs/quality/parity-baseline.md`, a new ADR, `docs/INDEX.md`, `dev/gaps.md`), dev and plan records
- **Desc**: S1 of [I-095](../.agents/plans/2026-12-06-agentic-core-reset.md#i-095-skills), D24–D27 as recommended: each harness adapter names its project and user skill folders, and a scenario's skills are placed there before the run (a project's committed into the fixture); the run records which skills' bodies reached the harness's own session records; scenarios P17 (a project skill the task needs: `ledger`'s `add-command` gives each command a `docs/commands/<name>.md` with `## Usage` and `## Example`, beside a decoy `benchmark` skill; "add a `count` command …") and P18 (a user skill: `release` writes the version alone to `.release`; in `temps`, "prepare release 0.2.0"), each with hidden checks and a reference. Acceptance: offline, `run.py --self-test` judges P17's and P18's fixtures FAIL and their references PASS; live on LM Studio `qwen4-35b-a3b`, P17 and P18 on koteli, opencode, Claude Code, Codex, pi, and Kilo, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo nemotron, recorded in the parity page with where each harness found the skill and whether it loaded it; the design of skills in a new ADR; a Skills row in `dev/gaps.md`; the runner's unit tests pass in the gate.
- **Live** (2026-12-09): each adapter names its skill folders and a scenario's skills are placed there, a project's in the starting commit; a run records the skills whose marked body reached the harness's conversation records. P17 and P18 each judge their fixture FAIL and reference PASS, and a reference without the skill's file reads PARTIAL; three mutations fail the new tests. On LM Studio Claude Code, Codex, pi, Kilo, and opencode (in a second run, with the skills in its own `.opencode/skills` and `~/.config/opencode/skills`) passed both, each loading the right skill and none the decoy; koteli read PARTIAL in 2 of 2 runs of each and on Kilo nemotron, never opening a skill. Found: opencode watches skill folders in the user's real home despite the scratch `HOME`, recorded as a limit. The design is [ADR-0020](../docs/adr/0020-skills.md); the results are in the [parity baseline](../docs/quality/parity-baseline.md#p17-and-p18-2026-12-09).

### I-093: memory changes the next session

#### T-388: I-093 S4 — taught memory live on LM Studio and Kilo nemotron
- **Status**: ✅ done | **Priority**: high | **Area**: live evidence, docs (`docs/quality/parity-baseline.md`, ADR-0019), dev and plan records
- **Desc**: S4 of [I-093](../.agents/plans/2026-12-06-agentic-core-reset.md#i-093-memory-changes-the-next-session), on koteli built from S2 and S3 with the runner recording tool calls and memory files (P78): P15 and P16 on LM Studio `qwen4-35b-a3b` and Kilo `nvidia/nemotron-3.5-super-vl:free`, compared with S1; P1–P12 once on LM Studio, compared with the baseline; the greenfield prompt (P12) judged by its rubric by hand on both; a client detached mid-turn re-attaching and following the turn to its end. Acceptance: each run judged by outcome and recorded in the parity page with where the preference was kept and whether `remember` was called; any loss with its cause.
- **Live** (2026-12-09): P15 and P16 PASS on LM Studio and Kilo nemotron with D23 (P16 on Kilo PARTIAL before it, the preference refused as untrusted); P1–P11 PASS on LM Studio in less time and fewer tokens than the baseline, no `remember` call; P12 by its rubric: LM Studio run 1 FAIL at the limit (one 2,057 s call; the cut-off turn's staged writes never reached disk), run 2 PASS, Kilo PASS; a client killed mid-turn re-attached and followed the turn to its end. Recorded in the [parity baseline](../docs/quality/parity-baseline.md#taught-memory-live-2026-12-09).

#### T-387: I-093 S3 — `/memory` in the TUI and `koteli-cli chat`, and the taught items in `koteli-cli memory list`
- **Status**: ✅ done | **Priority**: high | **Area**: protocol (`memory.list`'s `taught`, `memory.remove`), application (taught memory items and removal, the in-process runtime's memory home), kotelid (dispatch), client, cli (`memory list`, chat `/memory`), tui (`/memory`), docs
- **Desc**: S3 of [I-093](../.agents/plans/2026-12-06-agentic-core-reset.md#i-093-memory-changes-the-next-session), D21 and D22 as the user decided: `memory.list` gains the taught items, numbered across both scopes (the user's first), an additive field; `memory.remove` removes item n while its text still matches; `/memory` in the TUI and `koteli-cli chat` (in-process and `--resume`) lists them and `/memory remove <n>` removes one; `koteli-cli memory list` shows them beside the task-outcome items; the in-process chat reads and writes the user's real memory files. Acceptance: `/memory` lists both scopes' items and removes one by its number, a changed file refused; `koteli-cli memory list` shows the taught items; screens captured (drive-cli-chat, the TUI's harness).
- **Progress** (2026-12-08): built as D21 and D22 decide. Linked on the fixture model: `memory list` shows the taught items in text and JSON (`kind: taught`); a resumed chat lists them and removes item 1, the file keeping the other; the in-process chat lists the user's `~/.koteli/MEMORY.md`. Each of four mutations (`memory list` without them, the resumed chat ignoring `/memory`, the in-process chat with no memory home, the TUI ignoring `/memory`) fails the test that guards it. Screens (drive-cli-chat, 80x24): `/me` offers `/memory`, Tab completes it, `/memory` lists two items, `/memory remove 1` prints `Removed [user] use tabs` and the file keeps the other; exit 0 with the terminal restored; before S3 `/me` read "no such command". Full gate: 12 steps, 3,582 tests, 0 failed, 20 ignored, the GUI included. UNVERIFIED: the TUI's `/memory` on a screen (reducer tests only; its terminal suite is Windows-only).

#### T-386: I-093 S2 — taught memory: the files, `remember`, and the memory in every turn and worker
- **Status**: ✅ done | **Priority**: high | **Area**: application (taught memory store and loader, `remember` chat tool, chat turn guidance, task factory), agents (worker guidance), cli (linked tests, fixture model), docs
- **Desc**: S2 of [I-093](../.agents/plans/2026-12-06-agentic-core-reset.md#i-093-memory-changes-the-next-session), built as [ADR-0019](../docs/adr/0019-taught-memory.md) decides at the user's checkpoint ("as recommended, build S2"): `~/.koteli/MEMORY.md` and the project's `MEMORY.md` under its runtime directory, one item a line with its session and date; `remember` (scope and one line) offered on turns that may write, confirmed as a write; both files given to every turn and every task worker after `AGENTS.md`, at most 8 KiB each with the newest lines kept, as untrusted data (`memory:user`, `memory:project`). Acceptance, linked on the fixture model: `remember` writes its item to the scope's file; a new session after a daemon restart, and a delegated worker, get both files under the bound, labelled untrusted; a deleted line is gone from the next turn; an unknown scope is refused and writes nothing.
- **Progress** (2026-12-08): built as decided; the four linked tests (`apps/cli/tests/end_to_end/taught_memory.rs`) each failed before the change and pass after it, and each of five mutations (no memory in a turn, `remember` not offered, none for a worker's attempt, none wired at bootstrap, a worker dropping it) fails the test that guards it. Full gate passed: 12 steps, 3,568 tests, 0 failed, 20 ignored, the GUI included. Live runs are S4's; `/memory` is S3's.

#### T-385: I-093 S1 — P15 and P16 on all six harnesses, and the design of taught memory
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), live evidence, docs (`docs/quality/parity-baseline.md`, a new ADR, `docs/semantic/semantic-memory.md`, `docs/INDEX.md`), dev and plan records
- **Desc**: S1 of [I-093](../.agents/plans/2026-12-06-agentic-core-reset.md#i-093-memory-changes-the-next-session), D18–D20 as recommended: the runner's turns may start a new session (`new_session_before_turn`), in another project where the scenario names one, koteli's daemon started again there; scenarios P15 (a preference for this project: "remember: whenever you add a command-line flag, also document it in README.md under a `## Flags` heading", then, in a new session, "add a `--json` flag …") and P16 (a preference for every project: "every change you make gets a one-line entry in CHANGES.md" with a change in `wordstat`, then, in a new session in `temps`, "accept readings in Kelvin …"), each with hidden checks and a reference. Acceptance: offline, `run.py --self-test` judges P15's and P16's fixtures FAIL and their references PASS; live on LM Studio `qwen4-35b-a3b`, P15 and P16 on koteli, opencode, Claude Code, Codex, pi, and Kilo, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo nemotron, recorded in the parity page with where each harness kept the preference; the design of taught memory in a new ADR; the runner's unit tests pass in the gate.
- **Live** (2026-12-08): the runner's turns may start a new session, in another project, judged there; P15 and P16 each judge their fixture FAIL and reference PASS, and four wrong runs read PARTIAL. On LM Studio all six passed P15 (opencode, Codex, pi, and Kilo through a new project `AGENTS.md`, Claude Code through its auto memory, koteli by adding `## Flags` to README.md in the first session); only Codex passed P16 (2 of 2, through `~/.codex/AGENTS.md`), and koteli read PARTIAL in 2 of 2 runs and on Kilo, with P15 PARTIAL on Kilo too. The design is [ADR-0019](../docs/adr/0019-taught-memory.md); the results are in the [parity baseline](../docs/quality/parity-baseline.md#p15-and-p16-2026-12-08).

### I-090: tasks are the session's work list

#### T-384: I-090 S1 — P13 and P14 on all six harnesses, and the design of the session's task list
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), live evidence, docs (`docs/quality/parity-baseline.md`, a new ADR, `docs/INDEX.md`), dev and plan records
- **Desc**: S1 of [I-090](../.agents/plans/2026-12-06-agentic-core-reset.md#i-090-tasks-are-the-sessions-work-list), D14–D17 as recommended: scenarios P13 (many asks in one message: six small, independent changes to one fixture, a hidden check each, PARTIAL for some) and P14 (planned, steered, then done: "plan these four changes; do not change anything yet", then "drop the third, and add a fifth instead", then "go", koteli's daemon restarted before the third turn), each with hidden checks and a reference; the runner's third turn and koteli's restart between turns where it lacks them. Acceptance: offline, `run.py --self-test` judges P13's and P14's fixtures FAIL and their references PASS; live on LM Studio `qwen4-35b-a3b`, P13 and P14 on koteli, opencode, Claude Code, Codex, pi, and Kilo, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo nemotron, recorded in the parity page as a dated addition, each koteli loss with its cause; the design of the session's task list in a new ADR (record, tool, evidence of done, what each client shows); the runner's unit tests pass in the gate.
- **Live** (2026-12-08): The runner judges the project as each turn ended (`after_turn`), restarts koteli's daemon before a named turn, and stops a batch when the model server stops answering (found when this machine left its network mid-batch). P13 and P14 each judge their fixture FAIL and reference PASS offline; with real builds a run that also made the dropped change, or wrote a plan before go, reads PARTIAL. Live: koteli passed both on LM Studio (377 s, 1,460 s) and Kilo nemotron (123 s, 475 s); opencode, Claude Code, and pi passed both; Codex (the hour limit) and Kilo (its model's output limit) failed P14; no run of the 14 called a list tool. The design is [ADR-0018](../docs/adr/0018-session-task-list.md); the results are in the [parity baseline](../docs/quality/parity-baseline.md#p13-and-p14-2026-12-08).

### I-089: a parity baseline

#### T-383: I-089 S3 — the baseline: P1–P12 on every harness on LM Studio, koteli's twelve on Kilo nemotron, and the page
- **Status**: ✅ done | **Priority**: high | **Area**: live evidence, scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), docs (`docs/quality/parity-baseline.md`, `docs/INDEX.md`), dev and plan records
- **Desc**: S3 of [I-089](../.agents/plans/2026-12-06-agentic-core-reset.md#i-089-a-parity-baseline): P1–P12 on koteli, opencode, Claude Code, Codex, pi, and Kilo on LM Studio `qwen4-35b-a3b` (60 runs) and koteli's twelve on Kilo `nvidia/nemotron-3.5-super-vl:free`, with a second run of each cell where koteli's verdict differs from the best reference harness's; P12 judged by its rubric by hand. Acceptance: `docs/quality/parity-baseline.md` records the scoreboard, the commit, the harness versions, the model and its context, how to rerun it, and each koteli loss with its cause, read from the run's events, and the Initiative or `dev/gaps.md` row that owns it. Done 2026-12-08: the LM Studio batch (72 runs, 8 h 12 min) and the Kilo batch (12 runs) at koteli `91f70951`, then eight second runs (P12 on koteli and Kilo; koteli's P7, P8, P11; P11 again on koteli, opencode, and pi). P1–P11 passed on every harness in the batch; P12 by the rubric: koteli PASS then PARTIAL, opencode, pi, and Kilo PARTIAL, Claude Code and Codex stopped at the limit. koteli's one loss is P11, 1 of 3 against opencode's and pi's 2 of 2: `grep_code` reads the first 100 files its glob matches (a new gaps row), and a turn the failed-rounds guard stops answers with nothing it found (on the Interaction routing row); P7 and P8 trailed in one run only. Two runs reached outside their homes (Kilo's P12 copied tools into the user's `~/.local/bin`, pi's left servers running); the runner now puts the scratch `~/.local/bin` first on the PATH, stops a run's leftovers, and records both (`4d3b6137`), seen live in Kilo's second P12. The owners are proposals for the user.

#### T-382: I-089 S2 — scenarios P4–P12, and the Claude Code, Codex, pi, and Kilo adapters
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), dev and plan records
- **Desc**: S2 of [I-089](../.agents/plans/2026-12-06-agentic-core-reset.md#i-089-a-parity-baseline): scenarios P4 (a feature behind a flag), P5 (a failing test), P6 (a rename across files), P7 (two independent changes), P8 (a follow-up turn), P9 (a check, no change), P10 (another language), P11 (a large codebase), and P12 (greenfield), each with hidden checks and a reference solution; adapters for Claude Code, Codex, pi, and Kilo. Acceptance: the self-test judges all twelve fixtures FAIL and their references PASS; each of the four runs P1 on LM Studio `qwen4-35b-a3b` with its answer judged, or the reason it cannot run is recorded. Done 2026-12-07: self-test all twelve fixtures FAIL and references PASS; live on LM Studio `qwen4-35b-a3b`, Claude Code, Codex, pi, and Kilo each PASS on P1, and koteli PASS on P8 through a resumed turn ([plan](../.agents/plans/2026-12-06-agentic-core-reset.md#progress-log)).

#### T-381: I-089 S1 — the parity runner, and P1–P3 on koteli and opencode on LM Studio
- **Status**: ✅ done | **Priority**: high | **Area**: scripts (`scripts/parity/`, `scripts/tests/test_parity.py`), dev and plan records
- **Desc**: S1 of [I-089](../.agents/plans/2026-12-06-agentic-core-reset.md#i-089-a-parity-baseline), D5 and D13 as recommended: a runner kept in `scripts/parity/` (Python standard library) that runs a scenario on a harness in a scratch home on one model and judges the run by what it produced; the `shapes` fixture and scenarios P1 (a question), P2 (a one-file fix), and P3 (a coupled change), each with hidden checks and a reference solution. Acceptance: offline, `run.py --self-test` judges each fixture FAIL and each reference PASS; live on LM Studio `qwen4-35b-a3b`, koteli and opencode on P1–P3 (six runs) print verdict, wall time, tokens where reported, and files changed per cell, each backed by its transcript and judge output; the user's own `~/.koteli` and opencode homes keep their modification times; the runner's unit tests pass in the gate. Done 2026-12-07: self-test each fixture FAIL and reference PASS; live on LM Studio `qwen4-35b-a3b`, koteli and opencode each PASS on P1–P3; found and fixed: the koteli adapter's CLI reached the user's own daemon before the scratch daemon recorded its endpoint ([plan](../.agents/plans/2026-12-06-agentic-core-reset.md#progress-log)).

### I-088: real models by default

#### T-380: I-088 S3 — live from a fresh scratch home: no model set up, a login and a pick, the greenfield prompt, a re-attach
- **Status**: ✅ done | **Priority**: high | **Area**: live evidence (no code change expected), dev and plan records
- **Desc**: S3 of [I-088](../.agents/plans/2026-12-06-agentic-core-reset.md#i-088-real-models-by-default), on LM Studio `qwen4-35b-a3b` and Kilo nemotron, PASS / PARTIAL / FAIL per run: `ask` with nothing set up exits 3 with the setup line and calls no model; `koteli-cli login`, a pick, then the user's greenfield prompt built and run by hand; a client detached mid-turn re-attaches and follows the turn to its end. Done 2026-12-07: PASS on both, Kilo `nvidia/nemotron-3.5-super-vl:free` and LM Studio `qwen4-35b-a3b`, each step seen live from a fresh scratch home; the greenfield results (`tqol`, `tq`, `qol`) built and run by hand, each PASS with flaws ([plan](../.agents/plans/2026-12-06-agentic-core-reset.md#progress-log)).

#### T-379: I-088 S2 — with no model set up, `koteli-cli chat`, the TUI, and the GUI say so and how to set one up
- **Status**: ✅ done | **Priority**: high | **Area**: application (daemon status), cli (`chat` banner and start, `status`), tui (landing page, composer label), gui (sidebar status), docs
- **Desc**: S2 of [I-088](../.agents/plans/2026-12-06-agentic-core-reset.md#i-088-real-models-by-default): with no model set up, `koteli-cli chat`'s banner, the TUI's first screen, and the GUI's status show that no model is set up and the setup line, where they showed `mock`; after a pick they show its name. The daemon's status reports the line as it stands at each call, so a later login counts, and a pick made since start. Done 2026-12-07: linked (`chat_with_no_model_says_so_and_how_to_set_one_up` on the binary, `a_daemon_with_no_model_reports_later_logins_and_picks`, the TUI landing and label tests, the GUI sidebar test), each seen failing against the part it guards; seen on the real binaries in a scratch home, the TUI's screen through a pty ([plan](../.agents/plans/2026-12-06-agentic-core-reset.md#progress-log)).

#### T-378: I-088 S1 — with no model set up, a turn says how to set one, and `mock` runs only when named
- **Status**: ✅ done | **Priority**: high | **Area**: application (daemon config, bootstrap, backend registry, behavior factory, chat turn, model catalog), cli (`ask`'s exit status, linked tests), kotelid (flag help), infrastructure (seeded files), docs (configuration, interaction model, testing strategy, README, migration guide)
- **Desc**: D4 and D12 of the [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md#i-088-real-models-by-default): a daemon started with no `--llm-provider` and no remembered pick has no model; a turn on it fails before any model call with one line naming `koteli-cli login` (TUI `/login`) and `/models` or `ask --model`, or, when logged in, the logins and `/models`; `ask` exits 3; `--llm-provider mock` and `ask --model mock/mock` still answer offline; a migration guide states the change. Done 2026-12-07: linked (`a_first_run_says_how_to_set_up_a_model`, `a_named_model_answers_and_becomes_the_default`, `the_offline_model_answers_when_named`), the first two seen failing on the old code (exit 0, `mock` answered), the third failing against a catalog without `mock` and a daemon ignoring `--llm-provider mock`; seen on the real binaries in a scratch home ([plan](../.agents/plans/2026-12-06-agentic-core-reset.md#progress-log)).

### I-087: the root does the work

#### T-377: I-087 S5 — a repeated tool call is stopped, a turn at the turn limit keeps its work
- **Status**: ✅ done | **Priority**: high | **Area**: core (tool loop, chat turn), cli (fixture model, linked tests), docs (conversational agent, interaction model)
- **Desc**: F1 and F2 of the S4 live check, by D9–D11 of the [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md#i-087-the-root-does-the-work): a chat turn's third tool call in a row with the same arguments is not run and its result names the repetition, so a model that persists is stopped by the failed-rounds guard; a turn that reaches the turn limit keeps its staged writes and ends with an answer naming the limit, and `ask` exits 0; live, LM Studio's one-file fix ends with the fix on disk. Done 2026-12-07: linked (`loop_guards.rs`) and in `koteli-core` tests, each seen failing on the old turn (exit 1, the write gone); live, LM Studio's one-file fix passed its hidden test in 3 of 3 runs (46–87 s, exit 0), with no repeated call to stop ([plan](../.agents/plans/2026-12-06-agentic-core-reset.md#progress-log)).

#### T-376: I-087 S4 — live on LM Studio and Kilo: the root makes the change
- **Status**: ✅ done | **Priority**: high | **Area**: live checks (no production code), dev records
- **Desc**: S4 of the [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md#i-087-the-root-does-the-work), by [live-check-real-model](../.agents/skills/live-check-real-model/SKILL.md): on LM Studio `qwen4-35b-a3b` and Kilo `nvidia/nemotron-3.5-super-vl:free` (the user's pick), in auto mode with `ask --yes`, PASS / PARTIAL / FAIL per run judged by the result: a one-file fix and a coupled two-file change (a new variant and its `match`) made by the root that build and pass hidden tests; a question answered with no edit; the user's greenfield prompt built and run by hand; a client detached mid-turn that re-attaches with `chat --resume` and follows the turn to its end. Compared with the local baseline of 2 merges in 44 delegations.

#### T-375: I-087 S3 — a delegation of one file or one coupled group is refused
- **Status**: ✅ done | **Priority**: high | **Area**: core (task policy), application (behavior factory, `run_coding_task`, daemon bootstrap), cli (linked tests), docs (adaptive orchestration, conversational agent, interaction routing)
- **Desc**: D3 of the [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md#i-087-the-root-does-the-work): a chat turn's `run_coding_task` whose targets are one file, or one group the task policy joins (calls and references between them, a build manifest with its package, a new module with its declaring file), is refused before any task starts, naming the files and what joins them; two or more independent groups are accepted. The guard reads the same coupling the behavior factory plans from.

#### T-374: I-087 S2 — every message reaches the model
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, daemon config, chat turn), cli (`config validate`, linked tests), docs (routing, conversational agent, configuration, interaction model, migration guide)
- **Desc**: D2 of the [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md#i-087-the-root-does-the-work): `[router] mode` defaults to `advise`, an auto turn follows it, and no message is delegated without a model call; `decide` is read as `advise` with a warning, and the routed backend (`daemon/chat/routed.rs`) is deleted, as the user chose on 2026-12-06.

#### T-373: I-087 S1 — the auto-mode root edits files and runs commands itself
- **Status**: ✅ done | **Priority**: high | **Area**: application (chat turn, turn tools, router note, `run_coding_task`), cli (`ask`, linked tests), tui and gui (agent description), docs (routing, conversational agent, interaction model, configuration, security model)
- **Desc**: D1 of the [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md#i-087-the-root-does-the-work): the auto turn gets writing and the shell, each write and each command confirmed; `decide` no longer removes a turn's writing tools; the auto prompt, the targetless `Routing:` note, and `run_coding_task`'s description agree that the root makes small and coupled changes itself; `ask` fails on a denied write as on a denied delegation.

### I-086: a request to build something new is built, not answered

#### T-372: I-086 S3 — live: the user's greenfield prompt and a targetless change are delegated on LM Studio and Kilo
- **Status**: ✅ done | **Priority**: high | **Area**: live checks (LM Studio, Kilo), dev trackers
- **Desc**: S3 of the [I-086 plan](../.agents/plans/2026-12-05-i086-a-request-to-build-is-built.md), by [live-check-real-model](../.agents/skills/live-check-real-model/SKILL.md).

#### T-371: I-086 S2 — a change naming nothing in a project with files is a task whose targets the model chooses
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, chat), cli (linked tests), docs (interaction routing, conversational agent)
- **Desc**: D2 of the [I-086 plan](../.agents/plans/2026-12-05-i086-a-request-to-build-is-built.md); the router delegates and the turn-end notice is added only for a `new_task` with targets.

#### T-370: I-086 S1 — a change naming nothing in an empty project is delegated over the project
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, chat, task targets), cli (linked tests), docs (interaction routing)
- **Desc**: D1 and D3 of the [I-086 plan](../.agents/plans/2026-12-05-i086-a-request-to-build-is-built.md), and `.` accepted as a task target again (refused since 810f8609).

### I-085: the whole workspace is checked, and asking for a check fails nothing

#### T-369: I-085 S3 — asking to check the project runs its checks with no task
- **Status**: ✅ done | **Priority**: high | **Area**: core (validation port), infrastructure (validation), application (chat tools, auto prompt, bootstrap), cli (linked tests), docs (conversational agent, interaction routing, workflow)
- **Desc**: E1 of the [I-085 plan](../.agents/plans/2026-12-05-i085-whole-workspace-checks.md).

#### T-368: I-085 S2 — a test failing without the change does not fail it
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (validation), core (criteria), application (delegation report), docs (workflow)
- **Desc**: E3 of the [I-085 plan](../.agents/plans/2026-12-05-i085-whole-workspace-checks.md).

#### T-367: I-085 S1 — every Cargo check selects the whole workspace
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (validation), docs (workflow, evidence graph, adaptive orchestration)
- **Desc**: E2 of the [I-085 plan](../.agents/plans/2026-12-05-i085-whole-workspace-checks.md).

### I-084: a split change validates what it claims

#### T-364: I-084 S1 — the gateway asks the task's model when the planner is on `mock`
- **Status**: ✅ done | **Priority**: high | **Area**: application (factory), cli (linked tests), docs (adaptive orchestration)
- **Desc**: R1 of the [I-084 plan](../.agents/plans/2026-12-05-i084-split-validates-its-claims.md).

#### T-365: I-084 S2 — a new Rust module joins the target that declares it
- **Status**: ✅ done | **Priority**: high | **Area**: core (task policy), cli (linked tests), docs (adaptive orchestration)
- **Desc**: R2 of the plan.

#### T-366: I-084 S3 — `TypeCheck` fails a new `.rs` file no module declares
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (validation), docs (workflow)
- **Desc**: R3 of the plan.

### I-083: a real model builds a new tool from one sentence

#### T-363: I-083 S12 — a change made before the budget ran out is validated
- **Status**: ✅ done | **Priority**: high | **Area**: agents (worker), docs
- **Desc**: from live run S (Kilo free nemotron): F39 a worker's crate built, then the budget ran out on one more call and the change was discarded unvalidated. The user's choice (2026-12-03): hand a change written before the budget ran out to validation; an attempt that wrote nothing still fails on Budget.
- **Acceptance passed** (2026-12-04, live in part): a test seen failing first, the no-write guard seen failing under sabotage; the gate; the user's prompt rerun, on LM Studio 35B once the Kilo free quota ran out, the result built by hand.
- **Progress** (2026-12-03): built; test seen failing first, the guard under sabotage; gate passed. Run T got only 429 `PROMOTION_MODEL_LIMIT_REACHED` from Kilo's keyless free tier: the rerun waits on that quota (or a key, or LM Studio).
- **Live** (2026-12-04): run U on LM Studio 35B merged `qcmd`, which builds and runs by hand; no budget ran out, so F39 is UNVERIFIED live; F36 seen live.

#### T-362: I-083 S11 — the written stub is never written; a project that already warns keeps its own lint bar
- **Status**: ✅ done | **Priority**: high | **Area**: agents (repository tools), infrastructure (validation), docs
- **Desc**: from live run R (LM Studio 35B), the user's "go with the recommendations" (2026-12-03): F36 refuse a `write_file` whose content is only the `[written: …]` stub; F37 when `Lint` fails, lint the project without the change, and if that fails too, judge the change without `-D warnings`. F38 (a worker cannot read a dependency's API) is deferred: reading outside the project widens the security boundary, and no option was recommended.
- **Acceptance passed** (2026-12-03, live in part): tests seen failing first or under sabotage; the gate; the user's prompt rerun, on Kilo free nemotron at the user's request since LM Studio could not load the 35B, the result built by hand.
- **Progress** (2026-12-03): both built, F36 seen failing first, F37 seen failing first and under sabotage; gate passed. The rerun waits on the LM Studio host: it refuses to load the 35B ("Failed to load model" at 32k and 24k).
- **Live** (2026-12-03, on Kilo free nemotron at the user's request): run S built `wd`, a directory-bookmark CLI that builds and runs by hand; F36 and F37 did not trigger (UNVERIFIED live); F39 found.

#### T-361: I-083 S10 — a stall ends after one warning; a new manifest brings its entry file; Budget usage reported
- **Status**: ✅ done | **Priority**: high | **Area**: agents (stall watch), application (delegation targets), core or application (delegation report), docs
- **Desc**: from live run Q (LM Studio 35B): F33 a stall with no stronger tier runs on to the budget; the user's choice of 2026-12-03: warn the worker once, naming what it repeats, and end the attempt at the next stall. F34 a task whose only Rust target is a new `Cargo.toml` cannot pass its checks; the user's choice: add the crate's entry file (`src/main.rs`, or `src/lib.rs` for a library) to its targets. F35 a Budget failure reports 0 tokens.
- **Acceptance passed** (2026-12-03, live in part): tests seen failing first for each; the gate; the user's prompt rerun on LM Studio 35B (32k), the result built by hand.
- **Live** (2026-12-03): run R reported a Budget failure's tokens ("609140 tokens", F35); no worker stalled and no task targeted `Cargo.toml` alone, so F33 and F34 are UNVERIFIED live. The hand-built `qol` crate compiles and runs, but its five subcommands only print their arguments: no useful tool, for F36–F38.

#### T-360: I-083 S9 — longer limits for local providers; processes allowed
- **Status**: ✅ done | **Priority**: high | **Area**: application (delegation limits, backend resolution), infrastructure (source policy), docs
- **Desc**: the user's choices of 2026-12-02: F31 a delegated task on a local provider (`lm-studio`, `ollama`) gets a longer time limit (1800 s) and token budget (600 000), a cloud provider keeps 600 s and 200 000; F32 `std::process::Command` leaves SourcePolicy's forbidden list (`unsafe {` and the API-key names stay), an approved security-boundary change.
- **Acceptance passed** (2026-12-03, live in part): tests seen failing first for both; the gate; the user's prompt rerun on LM Studio 35B, the result built by hand.
- **Progress** (2026-12-02): both built, tests seen failing first or under sabotage, gate passed; the LM Studio rerun waits on the LM Studio host, which refuses to load any model.
- **Live** (2026-12-03): run Q on LM Studio 35B delegated on 600 000 tokens (the F31 limit, seen in its Budget failures); no tool was built, for F33 and F34, which S10 takes on with the hand-built result.

#### T-359: I-083 S8 — checks for a crate below the root
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (validation), docs (workflow)
- **Desc**: from live run L (LM Studio 35B): with no root `Cargo.toml`, TypeCheck, Lint, and Tests were skipped for `clipq/`, so code that does not compile merged PARTIAL (F30). Run them on the nearest manifest above the changed files.
- **Acceptance passed** (2026-12-02): a test seen failing first: a change to `clipq/src/main.rs` with a compile error, no root manifest, fails TypeCheck; the gate; the user's prompt rerun on LM Studio 35B and 20B, the result built by hand.
- **Progress** (2026-12-02): the tests seen failing under sabotage; gate passed; live run M ran TypeCheck on a nested `termqol/` crate. Runs N (35B) and O (20B) built no tool: F31 (600 s / 200k per task) and F32 (SourcePolicy refuses `std::process::Command`) wait on the user's decision.

#### T-358: I-083 S7 — live run J's findings
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (agent-ignore policy), application (chat turn), docs
- **Desc**: from live run J (LM Studio `minicpm5-2b`): F27 a `.git` below the project root is writable (the agent-ignore policy checks only the first component); F28 a turn whose every call is refused keeps calling until its timeout. F27 first.
- **Acceptance passed** (2026-12-02): `git_metadata_below_the_root_is_hidden_and_unwritable`, `a_target_inside_git_metadata_is_refused`, `the_loop_stops_after_rounds_in_which_every_call_failed`, and `a_chat_turn_whose_calls_keep_failing_ends_with_the_last_error` seen failing first, `a_round_with_one_working_call_resets_the_failed_rounds` under sabotage. Live on the stub: a nested `.git` target refused before any worker, a control merged; a chat delegating `.git` again and again stopped after 5 refused calls. Gate: `gate passed: 12 steps`. UNVERIFIED live: a worker's write into a nested `.git`.

#### T-357: I-083 S6 — a fair first try for a new project
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (workflow fatality, validation lint args), application (delegation criteria), docs (workflow, adaptive orchestration)
- **Desc**: the user's choices of 2026-12-02: a failed TypeCheck of a task that is no step of a split one is retried; a change creating the root `Cargo.toml` is linted without `-D warnings`; a delegation whose every target is new keeps `test:` criteria as prose.
- **Acceptance passed** (2026-12-02): `only_a_compile_error_among_hard_failures_is_retried` and `a_new_project_is_linted_without_failing_on_warnings` seen failing under sabotage; `a_test_criterion_for_code_that_does_not_exist_yet_is_prose` seen failing first. Gate: `gate passed: 12 steps`. Live run I (Kilo nemotron, the user's prompt, empty dir): merged on the first attempt, `ask` exit 0; the `qol` CLI built and its `pass`, `timer`, `todo`, `update` commands run by hand (see the plan).

#### T-356: I-083 S5 — cheaper attempts
- **Status**: ✅ done | **Priority**: high | **Area**: agents (worker tool-result shortening), docs (worker agent)
- **Desc**: the user's choice of cheaper attempts: from the call after the next, a successful `write_file`'s content and a `read_file` result a later change made stale are sent as one-line stubs.
- **Acceptance passed** (2026-12-02): both unit tests seen failing with `answered_and_seen` returning `None`. Live run I spent 142 217 tokens in its one attempt (run H's overran 210–213k); the share S5 saved is UNVERIFIED.

#### T-355: I-083 S4 — keyless login and the /v1 URL
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure (presets, provider factory), application (provider login), cli (login, linked test), docs (configuration)
- **Desc**: R6 and R7 of the [I-083 plan](../.agents/plans/2026-12-01-i083-real-model-greenfield.md): a provider with no preset is called with no key when none was given; a login URL naming only a server is stored with `/v1`, and `login` says so.
- **Acceptance passed** (2026-12-02): `cargo test -p koteli-cli --test end_to_end a_provider_logged_in_without_a_key_answers_without_one` → `1 passed`, the fixture saw no bearer key; with the old key rule it fails `API key required for 'kilo'`, the live error. Unit tests seen failing first: `a_provider_with_no_preset_and_a_base_url_needs_no_key`, `a_base_url_with_no_path_is_stored_with_v1` (`left: Some("http://192.168.0.200:1234")`). The paid-benchmark tests now use `deepseek` (a preset that needs a key) instead of the unknown `mistral`.

#### T-354: I-083 S3 — a second attempt for a greenfield task
- **Status**: ✅ done | **Priority**: high | **Area**: application (factory, task spend), infrastructure (validation messages), docs (adaptive orchestration)
- **Desc**: the user's choice A (2026-12-01): each attempt gets the whole token budget; the factory's token refusal of a retry is removed; `budget-usd` and the time check still bound a task. Also a failed compile's message names its error before its warnings (live run G showed only "unused import").
- **Acceptance passed** (2026-12-02): `a_retry_gets_the_whole_token_budget_again` (20 000 spent of 20 000, 25 000 spent, a 1 500-token review) passes; with earlier spend charged again it fails `the policy gateway spent the task's token budget (20000 of 20000 tokens)`. `a_compile_failure_shows_its_errors_before_its_warnings` seen failing first (the message began with the warning).

#### T-353: I-083 S2 — new paths and directory targets
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, run_coding_task), agents (repository tools), cli (linked test), docs (interaction routing)
- **Desc**: R3 and R4 of the plan: a change keeps the new files it names; a new extensionless target whose description names paths under it is a directory; a refused write names the paths the task may write.
- **Acceptance passed** (2026-12-02): `cargo test -p koteli-cli --test end_to_end a_routed_change_creates_the_new_file_it_names` → `1 passed`; with `may_create` always false it fails `the new file is not a target`. Unit tests seen failing first: the router (`left: ["src/lib.rs", "src/util.rs"]`), the directory form (`left: ["jump"]`), the refusal (`path 'src/b.rs' is not in the writable scope of this task`).

#### T-352: I-083 S1 — the picked profile runs the delegated work; a manifest keeps its package together
- **Status**: ✅ done | **Priority**: high | **Area**: shared (Task), application (chat turn, delegation, factory), core (task policy), cli (linked tests), docs (adaptive orchestration)
- **Desc**: R1 and R2 of the [I-083 plan](../.agents/plans/2026-12-01-i083-real-model-greenfield.md).
- **Acceptance passed** (2026-12-01): `cargo test -p koteli-cli --test end_to_end a_delegated_change_runs_on_the_profile_its_turn_answered_on` → `1 passed` (40 s); with the profile dropped in `daemon/chat.rs` it fails `left: "RetryExhausted"`, `files_written` failed, as the user's run. `a_new_binary_and_its_manifest_change_merge_together` → `1 passed`, plan step `["Cargo.toml","src/bin/qol.rs"]`, `cargo run --bin qol` prints `qol`; with `manifest_joins` disabled it fails `left: "Failed"`. Unit tests seen failing first. Gate: `gate passed: 12 steps`. Live, Kilo nemotron, the user's prompt in an empty dir: each delegation ran as one task on one worker (split per file before); no tool reached disk for other reasons (S3, strictness), see the plan.

### I-082: live linked scenarios on a real model

#### T-351: I-082 — live linked scenarios on LM Studio
- **Status**: ✅ done | **Priority**: medium | **Area**: cli (linked tests `live_model.rs`, harness `Scenario::live`, `spawn_cli`), docs
- **Desc**: the plan's live layer: the real `kotelid` and `koteli-cli` against a real model on an OpenAI-compatible server (`KOTELI_LIVE_BASE_URL`, `KOTELI_LIVE_MODEL`, defaulting to the LM Studio the plan names), `#[ignore]` so the gate never needs it: a question on the picked model, a change on the picked model through the pipeline with the daemon on `mock`, a cancelled delegation. They assert system behavior, never the model's code.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli-cli --test end_to_end live_ -- --ignored --test-threads 1` → 3 passed in 130 s on qwen3.6-35b; the change scenario failed with F21 undone (`an attempt did not run on the picked model`); the default run → 20 passed, 3 ignored.

### I-082 S5: the real-model path, live on LM Studio

#### T-350: I-082 S5 — what the live LM Studio run found, fixed
- **Status**: ✅ done | **Priority**: high | **Area**: shared (`Task.model`), application (factory model routing, model catalog wiring, world baselines, routed reply), core (attempt world version, `before_commit`, steer into retry feedback, `NOT_ALLOWED`), infrastructure (chat-model filter), protocol (`id_label`, `ROUTED_CALL_ID_PREFIX`), cli (`ask` refusal exit and stream, help), tui (task ids), docs
- **Desc**: the live run's findings F17–F26: a delegated task runs on its turn's model (F21, an optional task record field, approved by the user); an attempt names the world version its worker read (F17); a file's first commit is credited only with what it changed (F18); a stopped delegation says why, once, and a refusal exits 5 (F19, F20, F22); every command has help (F23); model lists leave out non-chat models (F24); a steer reaches the retry of a rejected attempt (F25); the TUI's short task ids tell tasks apart (F26).
- **Acceptance passed** (2026-12-01): unit tests for each and linked tests `a_delegated_change_runs_on_the_model_its_turn_chose`, `a_refused_delegation_fails_and_says_how_to_allow_it`, and new assertions in `an_edit_outside_koteli_is_observed_before_the_next_task_reads_it` and `a_merged_task_is_the_recorded_cause_of_its_file`, each seen failing under sabotage; the gate's tests. Live on LM Studio (qwen3.6-35b) from fresh binaries: a change on `ask --model` with the daemon on `mock` merged VERIFIED in 59 s without a restart; `read at world v2` after an outside edit; `helper v0`; a refusal exit 5; steer into a retried attempt kept; cancel, retry, resume with and without a checkpoint; the TUI's approval, deny, merge, `/models`, task detail (pty, pyte). UNVERIFIED: the GUI (compiled, not run on Linux).

### I-082 S5a: routed changes reach the pipeline

#### T-349: I-082 S5a — `decide` by default, a narrowed validation run told
- **Status**: ✅ done | **Priority**: high | **Area**: application (`RouterMode` default), core (`TurnChecks::narrowed_note`), infrastructure (workspace bash), cli (linked tests, harness `Scenario::configured`), docs
- **Desc**: F13 and F14 as the user decided 2026-12-01: `[router] mode` defaults to `decide` for every turn, so a change naming project files is delegated with no chat model call whatever agent the client names; `advise` keeps the old behavior. A chat turn's run of a validation command with the same program and subcommand but other arguments gets a note in its output that it is not kept as evidence.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli-cli --test end_to_end` → 18 passed; `a_named_agent_delegates_a_routed_change_without_a_model_call` failed with the default put back to `advise`; `under_advise_a_named_agent_runs_the_turn_on_its_model` passes only because the home `koteli.toml` is read; the Semantic World chat-write scenario now opts in to `advise`. Unit: `the_router_decides_unless_set_and_a_bad_mode_is_refused`, `a_narrowed_validation_command_is_told_it_is_not_kept` and `a_narrowed_validation_run_is_told_it_is_not_kept`, each seen failing under sabotage. UNVERIFIED: a real model's turn under the new default (S5's live run on LM Studio).

### I-082 S4: what a status says

#### T-348: I-082 S4 — a status in the words the user chose
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol (`TaskCheck::line`, `TaskAttempt::line`), application (delegation report, delegation progress), cli (`task cost <id>`, `ask` stream, linked tests `status_words.rs`), tui (check counts), docs
- **Desc**: findings F7, F8, F9, F10, F16, in the words the user chose 2026-12-01: a claims check reads `recorded (<counts>): …`; a merged attempt reads `applied to the working tree`, the wire keeping `committed`; `task cost` takes an optional task id; a delegation's lifecycle changes, evidence, and completion are never folded; a tool marker starts its own line.
- **Acceptance passed** (2026-12-01): unit tests for each, each seen failing under its sabotage (the claims check as passed, `committed` shown, no per-task timing rows, no unpriced Cost row, steps folded, the marker after unterminated text). Linked on the real binaries (`cargo test -p koteli-cli --test end_to_end status_words`, 3 scenarios), each seen failing under sabotage. Live on a scratch daemon and the stub: `ask` showed `created -> ready`, `ready -> running`, `running -> completed (+13 folded)`, `Commit accepted`, `Task completed`; `task status` showed `Check Claims | recorded (1 unchecked): …` and `Attempt 1 | applied to the working tree; …`; `task cost <id>` exit 0 with the attempt row, an unknown id `error: task … not found` exit 2; the TUI (pty, pyte) showed `Claims: recorded (1 unchecked): …` at 140x40 and `Checks: 3 passed, 3 skipped, 1 recorded` at 80x24. UNVERIFIED: the GUI's rendering (it calls the same `line()` methods; compiled, not run).

### I-082 S3: TUI readability

#### T-347: I-082 S3 — the TUI reads whole at 80 and 140 columns
- **Status**: ✅ done | **Priority**: medium | **Area**: tui (help pane, task list, task detail, `LoadTaskEvents`, status bar, confirmation pane, tool heading, composer), docs (interaction model)
- **Desc**: findings F4, F5, F6, F15. Help: a key column as wide as the longest key, wrapped descriptions under their column, scrolling. Task list: measured Kind and State, `…` on a cut description, `Created` only from 110 columns. Task detail: wrapped info sized to its lines, compact on a short screen, and the open task's events, its kept history (a task-filtered subscription from cursor 0 up to the live stream's cursor) merged with live ones. Status bar: no meter without a known window. Delegation prompt: `Approval required`, a waiting label, the wait left out of the call's time.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli --bin koteli` → `830 passed`; each view test seen failing under its sabotage (the fixed 14-column key, the 8-column Kind, no wrap, history from the live cursor, the unfiltered event list, `/?`, the destructive wording, `Thinking…`, a clock while waiting, the wait counted, no compact checks, no `…`). Live in a pty (pyte) on a scratch daemon and the stub, with a task delegated by `koteli-cli` before the TUI started: at 80x24 help shows `Ctrl+A / Ctrl+E     Line start / end` and `↓ 66 more`; the list shows `implement Merged PARTIAL` and `Append a marker comment to e…`; detail shows `Checks: 4 passed, 3 skipped`, the whole attempt through `read at world v0`, and the task's kept events; at 140x40 all seven checks and eight events; the status bar reads `ctx 0`; a TUI delegation opened `Approval required` / `Hand this change to a validated worker?` with `Delegating … · waiting for your answer` and `Waiting for your answer` in the composer, still so 3 s later. UNVERIFIED: a real terminal emulator (only pyte); the GUI (out of scope). Left as is: the daemon's denial text `destructive tool blocked by user` and the turn footer clock, which counts the whole turn.

### I-082 S11: linked scenarios per orchestration part

#### T-346: I-082 S11 — Semantic World linked scenarios
- **Status**: ✅ done | **Priority**: medium | **Area**: cli (linked tests `semantic_world.rs`, fixture model `WRITE:`), docs (testing strategy)
- **Desc**: the user's request (2026-12-01): linked tests grouped per Adaptive Orchestration part, Semantic World first. Four scenarios on the real `kotelid` and `koteli-cli`: a merged task, a chat turn's own `write_file`, an outside edit before the next task, a rejected change. Tests only; no production change.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli-cli --test end_to_end semantic_world` → `4 passed`. Each seen failing under its break: a task's commit left out of the world (`no task-made world version of src/util.rs`), the chat session dropped (`no world version names the chat session`), the outside-edit observation skipped (`no world version marks the outside edit`), the `Tests` check skipped (`a rejected change advanced the world`).

### I-082 S6–S10: log in to a provider, pick any model

#### T-345: I-082 S10 — models leave koteli.toml
- **Status**: ✅ done | **Priority**: high | **Area**: application (file config, `refuse_moved_keys`, `apply_remembered_model`), infrastructure (seeded `koteli.toml`), cli (`config show`, hermetic tests), docs (configuration, migration guide)
- **Desc**: the user's choice (2026-11-30): remove, not deprecate. `llm_provider`, `llm_model`, `llm_api_key`, `llm_base_url` are refused at both parse sites with the commands that replace them and the migration guide; with no `--llm-provider` the daemon starts on `~/.koteli/runtime/model.json` (key and base URL from the environment, then the login); the seeded file explains `/models`. Three tests that read the developer's own `~/.koteli` now use a scratch home.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli-cli --test end_to_end the_daemon_starts_on_the_model_chosen_last_and_refuses_old_model_keys` → `1 passed`: with no model flags, `status` names `stub`/`stub-large` and the fixture answers asked for `stub-large`; `llm_provider`/`llm_model` in the home file fail `config validate` with exit 2 naming `koteli-cli login` and the guide. Seen failing with the kept choice ignored (`the daemon does not run on the kept choice`) and with the refusal disabled (`the refusal does not say how to move the keys`).

#### T-344: I-082 S8c — the GUI chooses any model
- **Status**: ✅ done | **Priority**: high | **Area**: gui (`list_models` gateway, `LoadModels` effect, `/model` command and completion, thread `model`), docs (conversational agent)
- **Desc**: the GUI asks for `model.list` at connect and on a bare `/model`; `/model <words>` suggests the `provider/model` ids holding every word (at most 30) and `/model default`; choosing sets the thread's (or the draft's) model, sent as `model` on `chat_agent.start` and `conversation.send`; refused under a running turn, as `/agent` is.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli-gui` → `80 passed`; `the_model_command_lists_completes_and_chooses_a_model` seen failing with the model left out of the turn (`left: None`). UNVERIFIED: the GUI window itself (not run on the user's display).

#### T-343: I-082 S8b — log in from the TUI
- **Status**: ✅ done | **Priority**: high | **Area**: application (`provider_login`: the login rules), cli (login uses them), tui (`/login` and `/logout` panes, `login_dir`), docs (interaction model, configuration)
- **Desc**: `/login` lists the presets (marked when logged in) and another OpenAI-compatible server, filtered by typing; the form asks a preset's key (shown as `•`), a local server's base URL (default to edit), or a server's name, base URL, and optional key; a refused login stays open with the reason. `/logout` lists logins; `/logout <provider>` forgets one. The rules moved from the CLI to `koteli_application::provider_login`, shared by both. The TUI writes `~/.koteli` (none under `cfg(test)`) and notes that a remote daemon reads its own logins. The GUI picker is S8c.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli` → `817 passed`; the masking view test failed with the key drawn in clear. Live in a pty (pyte, 80x24) on a scratch daemon on `mock` with no CLI login: `/login` → another server → `stub`, `http://127.0.0.1:47581/v1`, key shown `••••••••` → "Logged in to stub. /models lists its models."; `credentials.json` mode `600`; `/models` listed `stub/stub-large` with no daemon restart; the question was answered `stub stub-large answers: which model are you?`.

#### T-342: I-082 S8a — the TUI `/models` pane lists every model
- **Status**: ✅ done | **Priority**: high | **Area**: tui (model picker model, update, view, session index `model_id`, turn `model`, `model.list` read), docs (interaction model, conversational agent)
- **Desc**: `/models` lists the agent's model, recent session choices, declared profiles, and each usable provider's models from `model.list` (asked when the pane opens, filled when it answers, with each unreadable provider named); typing filters, arrows pick and set the level, Esc clears the filter then closes; `/model provider/model` chooses without the pane. The choice is sent as `model` and saved with the TUI session (`model_id`). S8 split: `/login` and the GUI picker are S8b.
- **Acceptance passed** (2026-12-01): `cargo test -p koteli` → `808 passed`; the filter sabotaged (`|| true`) failed 3 picker tests; a real bug found by the tests and fixed: the level was dropped while the list loaded. Live in a pty (pyte, 80x24) with a scratch daemon on `mock` and `koteli-cli login stub`: the pane listed `stub/stub-large` and `stub/stub-small` under `stub`, typing `large` left one row, Right set `low`, Enter showed `Auto (stub/stub-large · low)`, a question was answered `stub stub-large answers: which model are you?` (stub log `POST model=stub-large`), the daemon kept `{"version":1,"model":"stub/stub-large"}`, and `/model mock/mock` switched without the pane.

#### T-341: I-082 S9 — a turn on any model, kept by the conversation
- **Status**: ✅ done | **Priority**: high | **Area**: protocol (`model` on `chat_agent.start` and `conversation.send`, `split_model_id`), application (model catalog endpoints, chat backend on a named model, session record `model`, default model file), cli (`ask --model`, linked test), docs (configuration, interaction model)
- **Desc**: a turn names `provider/model`; the daemon finds the provider as `model.list` does and builds its backend at the turn (a new login answers without a restart), prompt and tools staying the agent's. The session record keeps `model`; a model and a model profile replace each other. An explicit choice is kept in `~/.koteli/runtime/model.json` and answers later auto-mode turns that name neither. Done before S8 because the TUI picker needs it; the GUI picker moves to S8.
- **Acceptance passed** (2026-11-30): `cargo test -p koteli-cli --test end_to_end a_named_model_answers_and_becomes_the_default` → `1 passed`: on a `mock` daemon, a plain turn is answered by `mock`; `--model stub/stub-large` by the fixture, asked for `stub-large` with the stored key; the next plain turn by `stub-large` again; `openai/gpt-x` refused naming `koteli-cli login openai`; `--model stub` exit 2. Seen failing with the named-model path disabled (`the named model did not answer`) and with remembering disabled (`the last chosen model did not answer the next turn`). Unit tests: the replace rule (seen failing with it disabled: `left: (None, None)`), the default model file, endpoint lookup, `split_model_id`.

#### T-340: I-082 S7 — list every usable provider's models
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (provider model lists), protocol (`model.list`), application (model catalog service), client, cli (`models`, linked test), docs (configuration, interaction model)
- **Desc**: `model.list` lists the offline `mock`, the daemon's provider, logins, and presets keyed in the environment, each asked for its own list at once (10 s each, cached 10 minutes, `refresh` asks again), falling back to the models koteli knows with a reason free of URLs and keys; `koteli-cli models [--provider] [--refresh]` prints them as `provider/model`. One request instead of the plan's separate `provider.list`: each entry already names its source.
- **Acceptance passed** (2026-11-30): `cargo test -p koteli-cli --test end_to_end a_logged_in_provider_answers_with_its_stored_key` → `1 passed`: `models` lists `stub` with `origin: provider` and the fixture's `["stub","stub-large"]` read with the stored key, plus `mock`; `--provider openai` fails naming `koteli-cli login openai`. Seen failing with the list URL sabotaged (`origin: known`, `the server could not be reached`). Unit tests: provider list shapes and errors (4), the catalog's sources, fallback, cache, and refusal (5), the CLI text and JSON (2), the wire shape (1).

#### T-339: I-082 S6 — connect a provider
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (credential store, key resolution), cli (`login`, `logout`, linked test), docs (configuration)
- **Desc**: the user's request (2026-11-30) to connect providers like opencode: `koteli-cli login <provider> [--key|--key-stdin] [--base-url]` writes `~/.koteli/credentials.json` (0600 on Unix), `login --list` shows connected providers without keys, `logout <provider>` removes one; a provider's key resolves from the flag, then its env vars, then the store ([plan](../.agents/plans/2026-11-30-connect-and-models.md)).
- **Acceptance passed** (2026-11-30): `cargo test -p koteli-cli --test end_to_end a_logged_in_provider_answers_with_its_stored_key` → `test result: ok. 1 passed`; seen failing with the daemon's store fill disabled (`ask` exit 1: `unknown provider 'stub' requires an explicit base URL and model`). The profile fill's unit test seen failing with the lookup sabotaged (`left: ""`, `right: "stored-key"`). Live in a scratch `HOME`: `login openai` with no key → exit 2 `'openai' needs an API key`; a piped key stored; `login` lists `lm-studio  no key  http://127.0.0.1:1234/v1` and `openai  key stored`; `credentials.json` mode `600`; a second `logout openai` → exit 2. Gate: `gate passed: 12 steps`.

### User override: auto mode by default

#### T-338: no agent chosen by default — auto mode
- **Status**: ✅ done | **Priority**: high | **Area**: protocol (`AUTO_AGENT`), application (config default, profile resolver, chat turn shape, bootstrap), cli (ask), tui (Auto agent), gui (`/agent auto`), docs (configuration, interaction routing, migration)
- **Desc**: the user's instruction (2026-11-29): with no agent named, a turn runs in auto mode: no role profile, routed as under `decide` (a change naming files is delegated without a chat model call), own tools read and web only, delegation allowed. `default_agent` defaults to `auto`; a profile named `auto` refuses to start the daemon. Named agents unchanged.
- **Acceptance passed** (2026-11-29): `cargo test -p koteli-cli --test end_to_end` → `test result: ok. 7 passed; 0 failed`, among them `with_no_agent_named_a_change_is_delegated_without_a_chat_model_call` (seen failing with the default set back to `build`: no task) and `a_named_agent_runs_the_turn_on_its_model_as_before`. Unit tests seen failing first: the resolver (`agent profile "auto" is not configured`), the auto turn's permissions (with `write` sabotaged), the reserved name (check disabled), and GUI `/agent auto` (`Unknown agent profile`).

### I-082 Alpha hardening: what a user runs works, proven by linked tests

#### T-337: I-082 S2 — first run works offline
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (seeded agents.toml), application (bootstrap, config sources), cli (config show/validate, linked tests)
- **Desc**: F1, F2, F11: a profile that names no provider runs on the daemon's model (`inherit_daemon_model` at bootstrap), and the seeded `agents.toml` declares its four roles without a provider; `config show` and `config validate` read `~/.koteli/koteli.toml` when no project is found (`load_home_layered_daemon_file`); `config --help` describes both. Linked tests: `a_first_run_answers_its_first_question_offline`, `config_validate_checks_the_home_file_outside_a_project`.
- **Acceptance passed** (2026-11-29): `cargo test -p koteli-cli --test end_to_end` → `test result: ok. 5 passed; 0 failed`. Both new linked tests seen failing on the unfixed code: `profile "build" backend creation failed: API key required for 'anthropic'` (exit 1), and `No koteli.toml found — nothing to validate.` (exit 0 on a typo). Live, fresh `HOME`, no model flags: `status` `mock`, `ask "What is 2+2?"` → `[mock response to: What is 2+2?]`, exit 0, 0 WARN lines (8 before); `config validate` with `llm_provder` → exit 2 naming the home file.

#### T-336: I-082 S1 — the linked test layer
- **Status**: ✅ done | **Priority**: high | **Area**: cli (tests), quality (testing strategy), agents (live-check stub)
- **Desc**: `apps/cli/tests/end_to_end/` runs the real `kotelid` (on two free ports) and `koteli-cli` with an isolated `HOME` against a scripted OpenAI-compatible fixture model on an OS-assigned port: a question is answered; a one-file delegation merges and `task status`, `world entity`, and `memory list` agree; a change that breaks a test is rejected with the failing check named. The testing-strategy page names the unit and linked layers; the live-check stub answers prompts without `TARGETS:` (F12).
- **Acceptance passed** (2026-11-29): `cargo test -p koteli-cli --test end_to_end` → `test result: ok. 3 passed; 0 failed` in 16.82 s. Each scenario seen failing under its sabotage: stream text deltas dropped (`openai_compat.rs`) failed the question; committed bytes emptied (filesystem commit) failed the merge with `left: ""`; the `Tests` check skipped failed the rejection with `exit Some(0)`. The stub answered a plain question (`stub answer to: What does add do?`).

### I-081 Evidence from every change, not only tasks

#### T-335: I-081 S3 — a chat turn's checks as evidence
- **Status**: ✅ done | **Priority**: medium | **Area**: core (turn_checks, snapshot_pins, world evidence), infrastructure (validation commands, workspace executor), application (chat tools, chat turn, world, bootstrap)
- **Desc**: design decision 2 (C1): a chat turn's `bash` or `[[command_tool]]` run whose command line, trimmed and with no `workdir`, equals one of the project's validation commands (`ValidationConfig::commands`) is kept with its exit code and the hashes of the files it ran on; at commit each run is kept for the committed files holding those bytes and becomes a check item (`chat_check_evidence`), read by the Semantic World section, `world entity`, and `world why`.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and a scripted stub: a chat turn wrote `src/util.rs` and ran `cargo test --quiet`; `world entity` listed `[check passed · v1 · chat:…] Tests passed (chat …): cargo test --quiet`, `world why src/util.rs::helper` showed it `verified_by` under the chat turn, and the next worker on `src/util.rs` read it in its Semantic World section; a turn that ran the tests and then edited `helper` left only its commit item (`not kept` in the daemon log). Unit tests seen failing under sabotage: the hash comparison, the `workdir` rule, recording the items.

#### T-334: I-081 S2 — chat turns' and outside edits' commits as evidence
- **Status**: ✅ done | **Priority**: medium | **Area**: core (world evidence, causal_query), application (world, world_facts), protocol (world), infrastructure (world store tests), cli (world entity)
- **Desc**: design decisions 1, 3, and 4: `Evidence` with an optional `task` and `source`; `change_evidence` for a chat turn's or outside edit's version, recorded by `advance` and `observe`; the Semantic World section, `world entity`, and `world why` (`recorded_as`) read it.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: after a chat turn wrote `src/util.rs`, `world entity` listed `[commit passed · v1 · chat:…] committed src/util.rs (chat …)`, the next worker on it read the item in its Semantic World section instead of `UNKNOWN`, and `world why` showed it under `made_by a turn of chat …` (also closing I-079's unverified chat maker). Unit tests seen failing under sabotage: recording a change's item.

#### T-333: I-081 S1 — design evidence from every change
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (evidence graph)
- **Desc**: the [design](../docs/semantic/evidence-graph.md#evidence-from-every-change-design-i-081): commit items from chat turns and outside edits, a chat turn's run of the project's own validation commands as a check, `Evidence` with an optional `source`, and how the Semantic World section, `world why`, and `world entity` read them; fix the evidence page's outdated Status.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation (the project's own commands as a chat turn's checks, the optional `source` on `Evidence`, no memory from chat turns).

### I-080 Renamed and moved definitions keep their history

#### T-332: I-080 S3 — assumptions and memory follow a rename
- **Status**: ✅ done | **Priority**: medium | **Area**: core (assumption, runtime assumptions), shared (event, message), agents (steering), application (world, factory)
- **Desc**: design decisions 3 and 5: `AssumptionWorld::renamed` and `AssumptionTally::follow` move an open assumption to its definition's continuation before invalidation, with `Message::AssumptionsRenamed` telling the worker once; `WorldService::with_former` adds former ids to the definitions memory retrieval matches.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: a task's assumption about `helper` followed another task's rename (`assumed src/util.rs::assist#function … (open)`, the worker told, committed); a failure item about `helper` resting on a file no target depends on reached a task on `src/other.rs`, and an unrelated one did not. Unit tests seen failing under sabotage: following the rename at revalidation. Found: a decision item rests on the defining file, so a rename makes it stale regardless.

#### T-331: I-080 S2 — renames detected and followed by the world views
- **Status**: ✅ done | **Priority**: medium | **Area**: core (world renames, causal_query), application (world advance and observe, entity view), protocol (world), cli (world entity)
- **Desc**: design decisions 1, 2, and 4: `koteli_core::world::renames` (a block equal but for its name, a file equal in content, one-to-one); `advance` and `observe` record `renamed_to` edges; `world entity` names the former id; the causal walk follows renames back with `renamed_from` nodes. Measured: 2 of 47 `.rs` file renames in history were byte-identical.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: after a task renamed `helper` to `assist`, `world entity src/util.rs` showed `assist … (renamed from rust:src/util.rs::helper#function)` and `world why src/util.rs::assist` showed `renamed_from src/util.rs::helper#function` with v1 and v2, also after a restart; `causal.jsonl` held the `renamed_to` edge. Unit tests seen failing under sabotage: the name swap in the matcher, recording on commit.

#### T-330: I-080 S1 — design renamed and moved definitions
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (semantic world)
- **Desc**: the [design](../docs/semantic/semantic-world.md#renamed-and-moved-definitions-design-i-080): what a rename is (a block equal but for its name, a file equal in content), where it is kept (a `renamed_to` edge), and which consumers follow it (the causal walk, assumptions, memory).
- **Acceptance passed** (2026-11-29): the user accepted every recommendation (exact name-masked detection, the `renamed_to` edge, the walk and entity view in S2, assumptions and memory in S3, locks left conservative).

### I-079 Causal queries, with interruption as a cause

#### T-329: I-079 S3 — interruptions as causes, and `world_why`
- **Status**: ✅ done | **Priority**: medium | **Area**: core (runtime steers, timing, world, causal_query, assumption), application (world, tasks, chat world_why), protocol (task)
- **Desc**: design decisions 3 and 4: `AttemptTiming::steers` and `interrupted_by` from each steer that changes the course, recorded at delivery; the walk shows them under their task; `steered:` in `task status`; the chat agent's read-only `world_why` tool. `AssumptionWorld::record_invalidations` renamed `record_edges`.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: a held task on `src/lib.rs` sent `ask`, `interrupt`, and `release` by `koteli-cli agent steer`; its attempt listed `steered: ask "keep run returning a u32"; steered: interrupt`, `causal.jsonl` held two `interrupted_by` edges, `world why src/lib.rs` showed both under the task, and a chat turn `WHY: src/lib.rs` called `world_why` and got the tree. Unit tests seen failing under sabotage: recording at delivery, the interruption walk.

#### T-328: I-079 S2 — `world why`
- **Status**: ✅ done | **Priority**: medium | **Area**: core (causal_query, world), application (world, daemon tasks and application), protocol (world, method), kotelid (dispatch), client, cli (world why)
- **Desc**: design decisions 1 and 2: `koteli_core::causal_query::why` over world versions, edges, evidence, and task facts, typed and bounded; `WorldService::why` resolving the target; the `world.why` RPC; `koteli-cli world why [--depth]` as a tree; `WorldError::Unknown` for a target the world never tracked. Measured: 13 ms at 10,000 edges, 144 ms at 100,000 (debug).
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: `world why src/util.rs::helper` after four tasks printed v4 and v2 caused by their tasks with their evidence, v2 invalidating the third task's assumption `"helper returns 1"`, and v1; `world why <that task>` printed `retried_in attempt 2` triggered by the failed `assumptions` check; the same after a daemon restart; an unknown target refused with its reason. Unit tests seen failing under sabotage: newest-first order, the invalidated assumptions walk.

#### T-327: I-079 S1 — design causal queries and interruption
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (causal graph)
- **Desc**: the [design](../docs/semantic/causal-graph.md#causal-queries-and-interruption-design-i-079): the bounded backward query (`world.why`, `koteli-cli world why`), its answer and bounds, the `steer:` node and `interrupted_by` edge kept with each attempt, and the chat agent's read-only `world_why` tool.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation (the typed, bounded query; interruptions kept with the attempt; the chat agent's read-only `world_why` tool).

### I-078 A hierarchy root that hands work down semantically

#### T-326: I-078 S3 — staged steps' assumptions rolled up
- **Status**: ✅ done | **Priority**: medium | **Area**: core (assumption, runtime), application (world, tasks), protocol (task), infrastructure (workflow tests)
- **Desc**: design decisions 5 and 6: a staged step's assumptions roll up to its parent's attempt (`from_step`), kept apart from the parent's own; before the parent's workflow, its combined change's definitions (`AssumptionWorld::blocks_in`) invalidate one another step's staged change rewrote, `invalidated_by task:<step>`, published for the parent; the `assumptions` check names the step.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: a split task on `src/lib.rs src/util.rs` whose `lib.rs` step assumed `src/util.rs::helper` while the `util.rs` step rewrote it; the root's attempt 1 showed `assumed src/util.rs::helper#function at world v1: "helper returns 1" (invalidated by world v1, task …'s staged change, from step …)`, failed `assumptions` ("… assumed by step … (changed at world v1 by task …'s staged change)"), attempt 2 committed; `causal.jsonl` holds `assumption:<step>-a1 invalidated_by task:<sibling>`. Unit tests seen failing under sabotage: the block comparison, the notice skipped for a rolled-up assumption.

#### T-325: I-078 S2 — the handoff record
- **Status**: ✅ done | **Priority**: medium | **Area**: shared (task), core (assumption, runtime), agents (coordinator, spawn, assume, context), application (factory, tasks), protocol (task), cli (task status)
- **Desc**: design decisions 3, 4, and 7: `TaskBrief::handoff` (`from`, `intent`, `unknowns`, `assumptions`); `child_for` carries handed unknowns on, the factory hands a coordinator's steps the gateway's `missing_information`, `spawn_subtask` hands the parent's words and its worker's open assumptions; a fresh attempt of a handed task starts holding them (`from_task`); the worker's `handoff from task` block; the `Handoff` row and `inherited from` in `task status`.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: a coordinated task on `docs/a.md docs/b.md` whose gateway answer named a missing piece showed `Handoff | from task-…; unknowns: whether src/b.rs is part of the public API` on both steps, and the steps' workers' context began with `handoff from task …`; a directory task's worker assumed `src/util.rs::helper` and spawned `src/lib.rs`, whose `Handoff` row read `from task-…; intent "Append a marker comment to each target."; 1 assumption` and whose attempt showed `assumed src/util.rs::helper#function at world v2: "helper returns 1" (open, inherited from task-…)`. Unit tests seen failing under sabotage: the coordinator's unknowns, `spawn_subtask`'s handed assumptions, the fresh attempt's seeding.

#### T-324: I-078 S1 — design the hierarchy's root and the semantic handoff
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (agent model)
- **Desc**: the [design](../docs/agents/agent-model.md#the-root-and-the-semantic-handoff-design-i-078): what the root is in one daemon, what a Domain Lead keeps, the handoff record, which handoffs carry assumptions (down from `spawn_subtask`, up from staged steps), and how their invalidation is recorded against both.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation (the root as the delegation's top-level task, the handoff of only what the world does not hold, assumptions down and up) and the revised S2/S3 acceptance.

### I-077 A task's assumptions, kept and revalidated

#### T-323: I-077 S3 — assumptions invalidated by the world, and the commit precondition
- **Status**: ✅ done | **Priority**: medium | **Area**: core (assumption, runtime, workflow), infrastructure (workflow), application (world, bootstrap, tasks), agents (steering), shared (event, message), protocol (task), cli (events)
- **Desc**: design decisions 4 to 6: a commit (task, chat turn) or an observed outside edit that changes an entity an open assumption names marks it invalidated, tells the worker before its next turn, publishes `TaskAssumptionInvalidated`, and writes `assumption:<id>` `invalidated_by` `world:<v>`; the soft `assumptions` check refuses the attempt's commit until it is restated or withdrawn, and the retry continues from the checkpoint.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: a task on `src/lib.rs` assumed `src/util.rs::helper` and held while a second task changed `helper`'s body; the first was told (`TaskAssumptionInvalidated`, the worker's next turn carried the notice), its attempt 1 shows `(invalidated by world v2, task …)` and failed `assumptions`, its continued attempt 2 restated it at world v2 `(open)` and committed, and `koteli-cli world entity src/util.rs` lists `assumption:…-a1 invalidated_by world:2`. Unit tests seen failing under sabotage: the commit-time revalidation, the continuing retry rule, the dispatch revalidation, the under-lock check, the version comparison.

#### T-322: I-077 S2 — assumptions stated, kept, and listed
- **Status**: ✅ done | **Priority**: medium | **Area**: core (assumption, runtime), agents (assume), application (factory, world), protocol (task)
- **Desc**: `koteli_core::assumption` (resolve, tally, bounds); the mailbox's tally recorded as the attempt's `assumptions`, live in status and the stop's record, kept by a continued or interrupted-then-resumed attempt; `assume` / `withdraw` offered with a world, resolved by `WorldService`; `TaskAssumption` on the wire and in `task status`.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: a task on `src/lib.rs` assuming `src/util.rs::helper` showed `assumed src/util.rs::helper#function at world v1: "helper returns u32 and never panics" (open)` in `task status`, and the same in its JSON; a task whose `src/util.rs` was not yet tracked had `assume` refused ("names no definition the Semantic World tracks") and recorded nothing. Unit tests seen failing under sabotage: name resolution by kind, the open bound, continued-attempt seeding, the attempt line.

#### T-321: I-077 S1 — design assumptions
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (cognitive state)
- **Desc**: the [design](../docs/semantic/cognitive-state.md#assumptions-kept-and-revalidated-design-i-077): how a worker states an assumption, where it is kept, how the world invalidates it, what the worker is told, the commit precondition, and what survives a retry or restart.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation (worker tools, the soft `assumptions` check, the additive formats).

### I-076 Non-Rust public-API and coverage-gap factors

#### T-320: I-076 S2 — the non-Rust factors built
- **Status**: ✅ done | **Priority**: medium | **Area**: application (factory, non_rust_structure)
- **Desc**: `agent::non_rust_structure` (package roots by manifest, test files by language, `measure`); the factory's `non_rust_structure` scans once, targets included, globs the manifests of the targets' ecosystems, and adds public API and untested to the Rust counts.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub on a project with `web/` and `api/` packages: `task status` for `web/price.ts` (imported by `api/server.ts`, no test) showed `public API 1 (+0.02), coverage gap 1 (+0.01)`; `web/tax.ts` (imported by `web/tax.test.ts`) neither; `web/price.ts main.rs` showed `coverage gap 2 (+0.03)`, Rust and TypeScript combined. The workers failed as the stub edits only `.rs` and `.md`; the score is the plan's. Unit tests seen failing under sabotage: test files per language, package roots, public API, untested, a test the task writes, the factory's sum.

#### T-319: I-076 S1 — design the non-Rust factors
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (model router)
- **Desc**: the [design](../docs/operations/model-router.md#public-api-and-coverage-gap-for-non-rust-targets-design-i-076): from the I-053 S5 importer scan; package roots by each ecosystem's manifest; other-package importers as public API; test files by language, a target no test imports as untested; for every language the scanner reads.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation.

### I-075 Re-routing a stalled attempt

#### T-318: I-075 S2 — re-routing a stalled attempt
- **Status**: ✅ done | **Priority**: high | **Area**: shared (error), agents (stall, worker), core (agent, runtime), application (factory)
- **Desc**: [plan](../.agents/plans/2026-11-29-i075-s2-stall-reroute.md): `AgentError::Stalled`; `StallWatch`; the observer ends the loop at a turn's start when the attempt may move (`with_stall_reroute`), else logs once; `reroute_for_stall` and `stronger_tier` in the factory; the runtime continues a stalled task once (`stall_rerouted`) beside the context move. Refined with the user: with no stronger tier the attempt runs on, since the benchmark's 13-read scenario would otherwise fail.
- **Acceptance passed** (2026-11-29): live with a scratch daemon, the stub, and `fast` (`stub-fast`) and `balanced` (`stub-balanced`) profiles: the task routed to `fast` read `src/lib.rs` three times (`the attempt stalled … reason="the same read_file call 3 times"`), moved (`from=fast to=balanced`), continued from its checkpoint on `stub-balanced`, and merged `VERIFIED`; `task status`: `Routed | balanced, routed from fast: stalled on stub-fast (the same read_file call 3 times); continued on balanced`. Unit tests seen failing under sabotage: each signal and its reset, the worker's `Stalled` ending, the runtime's once-per-task guards for both moves, the tier step; a no-tier stall runs on.

#### T-317: I-075 S1 — design stall re-routing
- **Status**: ✅ done | **Priority**: high | **Area**: docs (model router)
- **Desc**: the [design](../docs/operations/model-router.md#re-routing-a-stalled-attempt-design-i-075): stalls counted by the worker's loop (4 turns of failed calls, one call 3 times in a row, 12 turns without an edit for a writer); `AgentError::Stalled(reason)`; the next tier up, or the strongest tier from a non-tier profile; once per task beside the context move; `plan.routed` `stalled on …; continued on …`.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation, the new error variant among them.

### I-074 Interaction scopes and interruption

#### T-316: a common word names no definition in chat routing
- **Status**: ✅ done | **Priority**: high | **Area**: application (router)
- **Desc**: found in T-315's live check: `router::scan` matched every word against definition names, so `a` named `fn a` and "what is a trait?" routed `project` (and "fix a bug" could have become a new task). A plain word now names a definition only with at least 3 characters and outside `PLAIN_WORDS`; one written as code (backticks, `::`, `_`, `()`, an inner capital) always may.
- **Acceptance passed** (2026-11-29): regression test `a_common_or_short_word_names_no_definition_unless_written_as_code` failed first (`what is a trait?`: `Project`) and passes; the existing router tests (`rename add`, a definition `add` of 3 letters) still pass. Live with a scratch daemon whose project defines `fn a`: `what is a trait?` → `scope ephemeral`, ``what does `a` return?`` → `scope project`.

#### T-315: I-074 S3 — interaction scopes
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, chat, scopes, compaction), core (model), protocol (chat), TUI (one literal)
- **Desc**: [plan](../.agents/plans/2026-11-29-i074-s3-scopes.md): `router::Scope` on each `Route` and its line; optional `scope` on core `Message` and wire `ChatMessage`, converted both ways; an ephemeral turn's messages marked at its end; `scopes::ScopedChatBackend` drops ephemeral messages before the last 3 user requests from each request; compaction summarizes without them.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and the stub: `ASKONLY: explain traits?` routed `scope ephemeral`, then four turns naming `src/lib.rs` routed `scope project`; the stub's requests held the question for three turns and not in the fourth (`chat history` without it), while `conversation.get` still held it with `"scope": "ephemeral"`. Found live: `what is a trait?` routed `project`, because the router matches the word `a` against `fn a` in the scratch project (recorded in `dev/gaps.md`). Unit tests seen failing under sabotage: the request wrapper, the marking, compaction's input; plus the scope table, the line, and the wire field's absence.

#### T-314: I-074 S2 — interruption from chat
- **Status**: ✅ done | **Priority**: high | **Area**: application (chat, injection, coding task)
- **Desc**: [plan](../.agents/plans/2026-11-29-i074-s2-interruption.md): `injection::{control_of, pick_steered}`; `CodingTaskPipeline::steer_worker` (pause kept and `Interrupt`, resume cleared and `Release`, redirect a kept ask); `CodingTaskRuntime::steer`; `ChatService::inject` steers before joining, with a notice, starting no turn.
- **Acceptance passed** (2026-11-29): live with a scratch daemon and a held stub worker: `conversation.send` "wait" returned the running turn with `joined_task`, `agent inspect` showed `Control paused` and `<task>.control.json` was kept; "go on" released it, the task merged, the file was gone, and the conversation held `Paused task-…` and `Resumed task-…`. UNVERIFIED live: redirect and the "Which task?" notice (unit-tested). Unit tests seen failing under sabotage: whole-message phrases, the ambiguous pick, the kept pause.

#### T-313: I-074 S1 — design scopes and interruption
- **Status**: ✅ done | **Priority**: high | **Area**: docs (interaction routing)
- **Desc**: the [design](../docs/semantic/interaction-routing.md#scopes-and-interruption-design-i-074): whole-message control phrases (English and Japanese) pause, resume, or redirect a running task picked as injection picks one, with a notice and never a cancel; scopes `ephemeral`, `project`, `task`, `conversation` in the `Routing:` note; an ephemeral exchange marked on the stored message (optional `scope`), left out of later requests after 3 turns and of the compactor's input.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation, the optional persisted field among them.

### I-073 Domain spend limits and named domains

#### T-312: I-073 S3 — named domains
- **Status**: ✅ done | **Priority**: high | **Area**: core (scheduler, runtime), application (config, bootstrap, coding task)
- **Desc**: [plan](../.agents/plans/2026-11-29-i073-s3-named-domains.md): `NamedDomains` (whole-segment prefixes, the longest winning, else the area) held by the scheduler; the domain gate, the running tasks it counts, its wait log, the runtime's usage record, and the spend refusal use it; `[scheduler.named_domains."<name>"] paths` parsed with refusals. Deviation from the plan: the longest prefix wins instead of the first in the file, since the TOML map keeps no order and keeping it needed a dependency feature change.
- **Acceptance passed** (2026-11-29): live with a scratch daemon, the stub, `[scheduler.named_domains.auth] paths = ["src/auth/"]`, and `[scheduler.spend.domains.auth] max_tokens = 20`: the first `src/auth/session.rs` task merged, the second was refused (`domain auth spent 75 of 20 tokens in the last 24 h; …`), and a `src/lib.rs` task merged; `usage.jsonl` named `auth` (the task and its implementer), `tests` (its Tester), and `root`. Unit tests seen failing under sabotage: whole segments, the longest prefix, the running tasks counted by name, the usage record's name, the duplicate-prefix refusal, the refusal by name.

#### T-311: I-073 S2 — domain spend limits
- **Status**: ✅ done | **Priority**: high | **Area**: core (usage log, domain_spend), application (config, bootstrap, coding task)
- **Desc**: [plan](../.agents/plans/2026-11-29-i073-s2-spend-limits.md): `UsageRecord::domain`; pure `domain_spend::{spent, refusal}`; `[scheduler.spend]` parsing; `run_coding_task` refuses a spent domain before submission, reading the usage log and the runtime's unfinished tasks.
- **Acceptance passed** (2026-11-29): live with a scratch daemon, the stub, and `[scheduler.spend] max_tokens = 20, window_hours = 1`: the first delegation to `root` merged (30 tokens), the second was refused (`domain root spent 30 of 20 tokens in the last 1 h; it frees from 2026-11-28 16:54 UTC`), and one to `docs` merged; `usage.jsonl` named both domains. UNVERIFIED live: a delegation running again after the window passes (the window is at least an hour; unit-tested). Unit tests seen failing under sabotage: the window, the domain match, at the limit, the per-domain override, the record's domain, the refusal before submission.

#### T-310: I-073 S1 — design domain spend limits and named domains
- **Status**: ✅ done | **Priority**: high | **Area**: docs (scheduler)
- **Desc**: the [design](../docs/core/scheduler.md#domain-spend-limits-and-named-domains-design-i-073): `max_tokens` / `max_usd` over a rolling `window_hours` (24); finished usage records in the window plus running attempts; a spent domain refuses new delegations, naming spend and when it frees; `[scheduler.spend]` and `[scheduler.spend.domains."<d>"]`; an optional `domain` field in usage records; `[scheduler.named_domains."<name>"] paths`.
- **Acceptance passed** (2026-11-29): the user accepted every recommendation, the optional persisted field among them.

### I-072 Tools without waiting, and steering across a restart

#### T-309: a task a graceful stop interrupted resumes at start
- **Status**: ✅ done | **Priority**: high | **Area**: core (runtime)
- **Desc**: found in T-308's live check. `Runtime::advance_agent` removed an agent's execution snapshot on every terminal move, the cancel a daemon stop makes included, so `clear_leftover_snapshots` found nothing and `resume_at_start` had no candidates (ADR-0017: "each snapshot a stop or crash left"). The stop now keeps the snapshot of each agent it cancels (`self.stopping`), as it already kept the task's record; a human's cancel still removes it.
- **Acceptance passed** (2026-11-29): regression test `a_daemon_stop_leaves_the_running_agent_s_snapshot_for_the_next_start` failed first (`left: []`) and passes; the human-cancel test still passes; `a_restart_brings_unfinished_tasks_back_as_interrupted_and_retryable` asserted an empty snapshot store after its own shutdown, which now keeps the stopped retry's snapshot, so it asserts what it meant: the snapshot the earlier daemon left was cleared at start (still failing when start stops clearing it). Live with a scratch daemon and the stub: a paused worker, `SIGTERM`, restart → `removed the agent snapshots a previous daemon run left … removed=1`, `resumed a task the previous daemon left running … retry=task-01a222b2-…`, the resumed worker under the kept interrupt (`Control paused`, `Model calls 0`), and after `release` the retry merged `VERIFIED`, with no `task retry`.

#### T-308: I-072 S3 — steering kept across a restart
- **Status**: ✅ done | **Priority**: high | **Area**: core (checkpoint store), infrastructure, application (steer, resumes, factory), agents (worker)
- **Desc**: [plan](../.agents/plans/2026-11-28-i072-s3-kept-steering.md): `ControlRequest` and `CheckpointStore::{set_control, control}`; `<task>.control.json` (`format: 1`, atomic, removed with the checkpoint); the steer handler keeps `interrupt`/`take_control` and clears on `release`; a retry carries it; the resumed worker starts `Interrupting` or `Controlled`; `unanswered_after_restart` notes a lost question.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub: a held worker was interrupted (`control.json` = `{"format":1,"control":"interrupt"}`), the daemon was stopped and restarted, and `task retry` resumed it as a new task whose worker started under the carried request (`a resumed worker starts under the kept control request … control=Interrupt`); `agent inspect` showed `Control paused`, `Model calls 0`, and the stub got no request; after `release` the file was gone and the task merged `VERIFIED`, its checkpoints removed. Deviation from the plan: the file is not 0600 (it holds only the request word, like the checkpoint's own mode). Found: the restart did not resume the task at start by itself (no reason logged; pre-existing, recorded in `dev/now.md`). Unit tests seen failing under sabotage: removal with the checkpoint, the format check, the steer mapping, the carry to the retry, starting under the request, the lost-question note.

#### T-307: I-072 S2 — `ask_human` without waiting
- **Status**: ✅ done | **Priority**: high | **Area**: agents (ask_human, worker), application (factory)
- **Desc**: [plan](../.agents/plans/2026-11-28-i072-s2-ask-background.md): `"wait": false` on `ask_human`, `BackgroundAnswers` owned by the attempt, joined by the worker's next turn or waited for by its answer on the wait clock; the factory hands it to the worker like background checks.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub; `koteli-cli ask --unattended wait` delegated and `koteli-cli chat --resume` answered the delegation and, 15 s later, the question: the worker asked at 738.9, wrote its file at 739.0, the reply came at 753.8 (`waited_ms=14936`), and its next turn carried `The human answered: hours`; the task merged. First found live: `-y` answers a worker's question as an approval, so a live check of a typed answer needs another client. UNVERIFIED live: an answer joining a turn while the worker still works (the stub worker finished first, so the wait path ran; the in-loop path is unit-tested). Unit tests seen failing under sabotage: the abort on drop, the pending refusal, the final wait on the wait clock, the option itself, the worker's extra turn.

#### T-306: I-072 S1 — design tools without waiting and kept steering
- **Status**: ✅ done | **Priority**: high | **Area**: docs (execution runtime)
- **Desc**: the [design](../docs/core/execution-runtime.md#tools-without-waiting-and-steering-across-a-restart-design-i-072): `ask_human {"wait": false}` through the background-check path, one pending, withdrawn with the attempt and noted to a resumed worker; `spawn_subtask` stays waiting (recorded missing); the last control request kept in `<task>.control.json` (`format: 1`), a resumed worker starting `Paused` or `Controlled`; pending decisions not kept, repeated under control.
- **Acceptance passed** (2026-11-28): the user accepted every recommendation, the new persisted file among them.

### I-071 Release readiness

#### T-305: I-071 S3 — changelog highlights
- **Status**: ✅ done | **Priority**: medium | **Area**: CHANGELOG
- **Desc**: six highlights for I-054 to I-070 (Semantic World, compiled context, per-criterion verification, the scheduler, work that survives restarts, paired daemons), each drawn from existing `### Added` entries.
- **Acceptance passed** (2026-11-28): `[Unreleased]` has `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, `Security`, each once, in order (checked by listing its `###` headings: no duplicate).

#### T-304: I-071 S2 — the drift fixed, the deferrals rewritten
- **Status**: ✅ done | **Priority**: high | **Area**: docs, dev (gaps)
- **Desc**: the four drift items S1 found, and the release scope's whole-row deferrals rewritten as missing-parts deferrals.
- **Acceptance passed** (2026-11-28), each claim checked against the code: the Project memory row says chat turns read the named files' memory (`factory.rs` `files_context` → `memory_of`, called from `ChatService::turn_context`); the adaptive-orchestration Status names I-070's claims and falsifier (`koteli_core::claims`, `ReviewingPipeline::falsify`), and AO7's deferral keeps only a falsifier on its own model; the ledger design notes the built section name (`factory.rs` `"conversation ledger"`); interaction routing's Status names `decide` (`[router] mode`, `daemon/config.rs`); the conversational-agent page links task injection; the conversational-agent and configuration dates refreshed after checking their content against I-062 to I-069 (every config key added since is on the configuration page). The whole-row table is empty; its 14 rows moved to the missing-parts table, each naming its row's "Missing" parts with a reason that holds today. The 14 uncovered rows stay in scope.

#### T-303: I-071 S1 — readiness checklist and audit
- **Status**: ✅ done | **Priority**: high | **Area**: docs (release runbook), dev
- **Desc**: the [readiness checklist](../docs/operations/release.md#readiness-checklist) (conditions and how to check each, no copied state); an audit of the docs pages I-060 to I-070 changed (a scan of every backticked code name against `crates/` and `apps/`, then each Status line read against what landed) and of the release scope.
- **Acceptance passed** (2026-11-28), state on that date: (1) 44 Partial rows, 30 covered by a deferral, 14 not (Root Coordinator, project memory, semantic memory, Context Compiler, the five Semantic World rows, interaction routing, task-to-model mapping, complexity scoring, input messages and async dispatch, domain resource limits); (2) all 14 whole-row deferrals have been partly built since 2026-11-26, some with reasons that no longer hold; (3) no polish Initiative yet; (4) gate green; (5) Windows-only checks UNVERIFIED (Linux host); (6) drift: the Project memory row says chat turns do not read memory (they do since I-062, `factory.rs` `files_context` → `memory_of`), the adaptive-orchestration Status and AO7 deferral predate I-070, the ledger's design names source `chat_ledger` (built as `conversation ledger`), interaction routing's Status omits `decide` (I-066), two page dates predate I-062 to I-069; (7) highlights predate I-055 to I-070; (8) the runbook's Limits stand; (9) 1,942 of about 2,500 commits. The user chose to fix all four drift items and to rewrite the whole-row deferrals as missing-parts deferrals, leaving the 14 uncovered rows in scope (S2).

### I-070 Claims and adversarial verification

#### T-302: I-070 S3 — the falsifier
- **Status**: ✅ done | **Priority**: high | **Area**: application (reviewer), core (claims)
- **Desc**: [plan](../.agents/plans/2026-11-28-i070-s3-falsifier.md): `ReviewingPipeline::falsify` asks the review's model, under `FALSIFIER_PROMPT`, to refute each criterion only reviewed; grounded refutations turn the finding unmet (`falsifier: …`); tokens and usage summed into the review's; the benchmark's scripted model answers it.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub on `src/auth/session.rs` with two criteria: the stub falsifier refuted criterion 2 once with a line of the change; the review failed (`criterion not met: the crate still builds — src/auth/session.rs: `pub const TTL: u64 = 1800; // edited by hand` (falsifier: scripted refutation)`), the attempt retried and merged `VERIFIED`; `evidence.jsonl` kept `2. refuted (falsifier quotes …)`; the Tester's falsifier request left out criterion 1, which its test proved. Unit tests seen failing under sabotage: grounding, the reviewed-only filter, token counting, asking at all, the claim's wording.

#### T-301: I-070 S2 — a claim per criterion in the report
- **Status**: ✅ done | **Priority**: high | **Area**: core (claims, verification), application (reviewer, report), agents (coordinator)
- **Desc**: [plan](../.agents/plans/2026-11-28-i070-s2-claims.md): pure `koteli_core::claims` (derive, record, parse, merge); the reviewing pipeline records `Claims` for every task with criteria; `assess` ignores it; the report lists the merged claims; the Tester is told `criterion_<n>_…`.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub on `src/auth/session.rs` with two criteria: the Tester wrote `criterion_1_it_builds`, `Tests` passed, the report listed `1. proven (test tests/koteli_01a2221a.rs::criterion_1_it_builds): …` and `2. reviewed: the crate still builds`, verification stayed `VERIFIED`, `Claims` was not in the checks line, and `evidence.jsonl` held both sub-tasks' `Claims:` statements. Unit tests seen failing under sabotage: the Tests requirement, the met-section reading, merge order, findings reaching claims, `assess` ignoring `Claims`, the report block and checks-line filter, the Tester naming.

#### T-300: I-070 S1 — design claims and the falsifier
- **Status**: ✅ done | **Priority**: high | **Area**: docs (adaptive orchestration)
- **Desc**: the [design](../docs/core/adaptive-orchestration.md#claims-and-adversarial-verification-design-i-070): a claim per criterion (`proven`, `refuted`, `reviewed`, `unchecked`); the tester names tests `criterion_<n>_…`, proven when such a test is in the change and `Tests` passed; a `Claims` report block and `check` evidence; one falsifier request per review for unproven met criteria, grounded by the reviewer's rule.
- **Acceptance passed** (2026-11-28): the user accepted every recommendation. Evidence recorded: I-032's system-checked forms, the tester's unlinked tests, the review as a decision, `met` needing no quote.

### I-069 Semantic compaction: the conversation's ledger

#### T-299: I-069 S3 — the compactor told about the ledger
- **Status**: ✅ done | **Priority**: medium | **Area**: application (compaction)
- **Desc**: a sixth rule in `COMPACT_SYSTEM_PROMPT`: task outcomes live in the conversation ledger; keep goals, decisions with reasons, and outstanding requests.
- **Acceptance passed** (2026-11-28): live with the scratch home's `compactor` profile on the stub: `conversation.compact` ran `method: llm`, removed 5 messages, and the compactor's system prompt carried the rule (stub: `compactor rule 6: yes`). Unit test: the prompt holds the rule.

#### T-298: I-069 S2 — the conversation's ledger in each chat turn
- **Status**: ✅ done | **Priority**: high | **Area**: application (ledger, world, factory, chat service, application)
- **Desc**: [plan](../.agents/plans/2026-11-28-i069-s2-ledger.md): pure `ledger::ledger`; `WorldService::changes_by_task`; `files_context` takes the ledger as its first section (and gives only it when no file is named); `ChatService::with_task_ledger(TaskService)`.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub: a conversation delegated `task-01a221bc-78ec-…` (merged VERIFIED); `conversation.compact` removed 4 of its messages (local fallback); the next turn's request carried `Compiled context at world v45: … (conversation ledger)` and `task-01a221bc-78ec-… merged (VERIFIED): Ledger task one.`. Found live and fixed: a turn naming no file listed an empty Semantic World section. Only one task was delegated live: the stub answers any request whose history holds a tool result with "done", so a second delegation in the same conversation never reached it. Unit tests seen failing first: the ledger (order, cap, sub-tasks, changed since, `Open:`), `changes_by_task`, the ledger first and alone in `files_context` with a world.

#### T-297: I-069 S1 — design the conversation's ledger
- **Status**: ✅ done | **Priority**: high | **Area**: docs (Context Compiler)
- **Desc**: the [design](../docs/semantic/context-compiler.md#semantic-compaction-the-conversations-ledger-design-i-069): one line per top-level delegated task (newest 20: id, state, verification, description, changed definitions with world versions and "changed since"), `Open:` lines; the first section of every fresh turn's compiled context (`chat_ledger`), derived each turn, never stored; one sentence for the compactor.
- **Acceptance passed** (2026-11-28): the user accepted every recommendation. Evidence recorded: prose-only compaction; task records keep session, state, and verification; `caused_by` links a task's version to its definitions.

### I-068 Recent events for reviewers

#### T-296: I-068 S1 — the reviewer's recent events
- **Status**: ✅ done | **Priority**: medium | **Area**: application (reviewer)
- **Desc**: [plan](../.agents/plans/2026-11-28-i068-review-events.md): `ReviewHints.events` from `recent_events_of`; `compiled_hints` adds `review_recent_events` after the world facts, `UNKNOWN` when the journal cannot be read.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub reviewer: a reviewed task on `src/auth/session.rs` sent the reviewer `[Task: …] [Compiled context at world v43: …] [Semantic World: …] [Recent events about these files, …]`. Unit tests seen failing first: the section's source and order, the `UNKNOWN` line.

### I-067 Rough edges

#### T-295: I-067 S3 — conflict wording and the running-task lookup test
- **Status**: ✅ done | **Priority**: medium | **Area**: application (world conflicts, coding-task pipeline), infrastructure (workflow test)
- **Desc**: the world's conflict text reads `… since <path> was read` instead of `… since this task read <path>`; the runtime's lookup of a conversation's running tasks is the pure `running_of`, unit-tested.
- **Acceptance passed** (2026-11-28): the three tests pinning the conflict text assert the new wording; the new `running_of` test (a conversation's coordinated task and its step with its worker, not a finished task or another conversation's) failed with the descendant walk or the finished-task filter broken.

#### T-294: I-067 S2 — `chat --resume` sends during a running turn
- **Status**: ✅ done | **Priority**: high | **Area**: cli (chat resume)
- **Desc**: `follow` routes a typed line to the prompt the turn waits on (`PromptLines` marks when the renderer reads one) or else sends it to the conversation and prints the outcome; `/exit` typed during a turn ends the chat when it ends.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub holding a worker: `chat --resume <conversation>` followed the running turn, and a line typed meanwhile printed `Sent to task-01a2215e-ece5-… (its worker reads it before its next step)`; the worker's next request carried it. Unit test seen failing first: a line typed while a followed turn runs is sent while it runs (not after), and `/exit` waits for the turn.

#### T-293: I-067 S1 — the journal lock held for a moment by a fork
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (event journal)
- **Desc**: [plan](../.agents/plans/2026-11-28-i067-s1-journal-lock.md): `take_lock` retries every 50 ms for up to 2 s while the lock file names this process; another process's lock fails at once.
- **Acceptance passed** (2026-11-28): the new test (a lock duplicated as a fork's inherited descriptor, released after 300 ms) failed before the fix with exactly the gate's shape, `Locked { holder: "pid <this test process>" }`, and passes after it; a lock naming another pid still fails at once (under 500 ms). The gate's flake itself depends on another test's fork landing in that moment, so it cannot be forced; the mechanism is what the test reproduces.

### I-066 Routing without a model call

#### T-292: I-066 S1 — `decide` delegates a `new_task` turn without a model call
- **Status**: ✅ done | **Priority**: high | **Area**: application (chat service, routed backend)
- **Desc**: [plan](../.agents/plans/2026-11-28-i066-routed-delegation.md): `RoutedDelegation` answers the turn's first call with one `run_coding_task` (message, routed targets) and its second with the report (unwrapped from the untrusted-data framing; a refusal said to the user); chosen under `decide` for a fresh `new_task` route.
- **Acceptance passed** (2026-11-28): live with `[router] mode = "decide"` on the scratch daemon: `ask "fix the comments in src/lib.rs"` merged `task-01a2213f-5b54-…` with the report as the reply, and the stub logged no chat request; `ask "change the TTL in src/auth/session.rs"` replied `The routed task did not run: … needs \`acceptance_criteria\` …` with no chat request. Found live and fixed: the reply first carried the untrusted-data wrapper. Unit tests seen failing first: one delegation with this turn's call id (an earlier turn's result ignored), the report as the reply at no tokens, a refusal said to the user.

### I-065 The policy gateway's compiled context

#### T-291: I-065 S1 — the gateway's question carries its targets' history
- **Status**: ✅ done | **Priority**: high | **Area**: application (policy gateway, factory)
- **Desc**: [plan](../.agents/plans/2026-11-28-i065-gateway-context.md): `policy_gateway::ask` takes an optional history sent after the question (`gateway_context`); `ask_gateway` passes `files_context` (the renamed `chat_context`) of the targets when the task may read.
- **Acceptance passed** (2026-11-28): live with a scratch daemon whose `planner` profile was the stub: two runs of a task on `docs/a.md` and `docs/b.md` (coupling unknown to the code graph, so the gateway is asked); the second run's gateway request carried `Compiled context at world v39: 1287 of 16384 bytes for hints (project memory, Semantic World, recent events).`, the first run's merged decision on both files, and its `wrote docs/a.md`/`docs/b.md` and `completed` events. Unit test seen failing first: the history follows the question as data, and none when not given.

### I-064 Peers across machines

#### T-290: I-064 S2 — `peer events --follow`
- **Status**: ✅ done | **Priority**: high | **Area**: cli (peer events)
- **Desc**: [plan](../.agents/plans/2026-11-28-i064-s2-follow-events.md): `follow_events` reads from the last cursor every 2 s, prints only new records (NDJSON with `--output json`), and ends at `--timeout` with `next cursor: N`.
- **Acceptance passed** (2026-11-28): live with B over TLS: `peer events btls --cursor 2183 --follow --timeout 60` while A's held task `task-01a2211f-145e-…` ran on B printed that task's `TaskCreated`…`AgentNodeMessage` at +7 s and its model and tool calls at +16 s, after the hold, and ended `next cursor: 3126`. Unit tests seen failing first: each record once from the last cursor until the timeout; JSON lines without a cursor line.

#### T-289: I-064 S1 — peers over the TLS listener
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (`Peer.fingerprint`), client (public fingerprint and loopback checks), application (the peer connection), cli (`peer add --fingerprint`, `pair --peer`)
- **Desc**: [plan](../.agents/plans/2026-11-28-i064-s1-tls-peers.md): the optional `fingerprint` in `peers.json` format 1; `peer add` validates it and refuses a non-loopback address without one; the connection sets `tls_fingerprint` and refuses the same case; `pair --peer` prints the TLS line.
- **Acceptance passed** (2026-11-28): live with B listening on TLS 127.0.0.1:47545 (its TCP port 47540 unused by A): `pair --name tlsa --peer` printed `peer add <name> <this-machine>:47545 <token> node-… … --fingerprint sha256:f08b…`; A's `peer run btls` over it merged `task-01a220eb-0f9f-…` (B: `client authenticated with a client token client=peer-tlsa`, key bound), and `peer task btls` read it back; a wrong fingerprint was refused (`the daemon's certificate fingerprint is sha256:f08b…`; B: `remote TLS handshake failed`); `peer add bnet 10.0.0.5:47545 …` without one exited 2 (`not a loopback address`). Unit tests seen failing first: the loopback rule and validation, the `pair --peer` TLS and loopback lines, the stored field.

### I-063 Task injection

#### T-288: I-063 S3 — task injection's edge cases
- **Status**: ✅ done | **Priority**: high | **Area**: live verification (no code change)
- **Desc**: the cases of the [design](../docs/semantic/interaction-routing.md#task-injection-design-i-063) beyond S2, checked live with S2's code.
- **Acceptance passed** (2026-11-28): live with a scratch daemon, the stub holding workers, and a raw TCP client: a question while `task-…` ran → `conflict` (`TurnInProgress`), never in a worker request; after the turn ended, a change request → a new turn (no `joined_task`); a task on `src/auth/session.rs` running as a coordinator (`…eefa`) with a step (`…eeff`) and a pending tester → the message naming the file joined `…eeff`, whose worker read it; with two running and a message naming none → `conflict`. No code changed, so no new tests.

#### T-287: I-063 S2 — a message joins the running task it names
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, chat service, coding-task pipeline, injection), protocol (`joined_task`), kotelid and cli (error mapping), cli (chat resume)
- **Desc**: [plan](../.agents/plans/2026-11-28-i063-s2-task-injection.md): `injection::pick`; `CodingTaskRuntime::{running_tasks, ask}`; `CodingTaskPipeline::ask_worker` (kept ask, then the mailbox); `ChatService::inject` before `TurnInProgress`; `ChatSessionError::TaskNotWorking`; `ChatSessionStartResult.joined_task`; the notice through the store's queue.
- **Acceptance passed** (2026-11-28): live with a scratch daemon, the stub holding the worker's turn, and a raw TCP client: `conversation.send "INJECTED: also handle the empty case in src/lib.rs"` while `ask` waited on `task-01a220c3-8aab-…` returned `{"joined_task": "task-01a220c3-8aab-…", "status": "running"}`, the daemon logged `a message joined a running task`, the worker's next request carried the message, the task merged, and the conversation ended with the `task_notice` `Sent to task-01a220c3-…: "INJECTED: …"`. Found live and fixed: a delegated task's `session` is the conversation id, not the turn's session id. Unit tests seen failing first: the pick (named, newest, sole, question, none), `is_question`, the notice text, the wire field. UNVERIFIED: no unit test covers the runtime's running-task lookup (live only); `chat --resume` follows a running turn before reading input, so it cannot itself inject (a TUI or other client can).

#### T-286: I-063 S1 — design task injection
- **Status**: ✅ done | **Priority**: high | **Area**: docs (interaction routing)
- **Desc**: the [design](../docs/semantic/interaction-routing.md#task-injection-design-i-063): a send while the conversation's turn runs joins a running task it delegated when the message names that task's files or definitions (or, with one running task, any non-question); it becomes a steering ask to the running worker, refused with "try again" when none runs; no new turn, `joined_task` on the result, a notice in the conversation; several tasks pick the one named, else the newest; questions are never injected.
- **Acceptance passed** (2026-11-28): the user accepted every recommendation. Evidence recorded: one turn per conversation (`TurnInProgress`), a delegating turn waits for its task, durable steering asks.

### I-062 The chat agent gets the project's history

#### T-285: I-062 S3 — recent events in a chat turn's compiled context
- **Status**: ✅ done | **Priority**: high | **Area**: application (factory, world facts)
- **Desc**: [plan](../.agents/plans/2026-11-28-i062-s3-chat-events.md): task-free `recent_events_of`; the chat context's third section; the world facts preamble says "these files".
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub: after task `task-01a220aa-…` on `src/lib.rs`, `ask "… what happened to src/lib.rs lately?"` carried `Compiled context at world v27: 1690 of 16384 bytes for hints (project memory, Semantic World, recent events).`, the memory's decision, the fact for `fn a`, and `Recent events about these files` with that task's `completed` and `wrote src/lib.rs`. Unit test seen failing first: the events section in `chat_context`.

#### T-284: I-062 S2 — a chat turn's compiled context
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, factory, chat service, bootstrap)
- **Desc**: [plan](../.agents/plans/2026-11-28-i062-s2-chat-context.md): `router::named_files` (the router's scan for every class, 8 files); `ApplicationBehaviorFactory::chat_context` (task-free `memory_of`, `world_facts_of`; fixed 16 KiB); `ChatService::with_turn_context` adds a `chat_context` guidance message after the router's line.
- **Acceptance passed** (2026-11-28): live with a scratch daemon and the stub: `ask "… why does \`TTL\` matter?"` → the chat request carried `Compiled context at world v26: 915 of 16384 bytes for hints (project memory, Semantic World).`, the memory's merged decision on `src/auth/session.rs`, and `const src/auth/session.rs::TTL (block changed at v21 outside koteli): review passed — …`; `"what is the weather?"` carried none. Unit tests seen failing first: `named_files` (a question, a path, definitions, the cap), `chat_context` (memory under the chat budget, nothing named, nothing kept). Noted: the world facts preamble says "your target files" in chat too.

#### T-283: I-062 S1 — design the chat agent's compiled context
- **Status**: ✅ done | **Priority**: high | **Area**: docs (Context Compiler)
- **Desc**: the [design](../docs/semantic/context-compiler.md#the-chat-agents-projection-design-i-062): files and definitions the last user message names (router scanner, every class and mode, at most 8 files); memory, world facts, recent events; one guidance message `chat_context`, never stored; a fixed 16 KiB; no hand-over to delegated tasks; nothing when nothing is named.
- **Acceptance passed** (2026-11-28): the user accepted every recommendation. Evidence recorded: guidance is per turn and unstored; the router keeps names only for `new_task`; workers already compile their own.

### I-061 The Semantic World sees every change

#### T-282: I-061 S4 — task records keep their commit id
- **Status**: ✅ done | **Priority**: high | **Area**: core (task record, runtime), application (world causal edges)
- **Desc**: [plan](../.agents/plans/2026-11-28-i061-s4-commit-id.md): `TaskRecord.commit` (optional within version 1); the runtime keeps it beside the committed files, saves it, and reloads it; `caused_by` uses it before the file match.
- **Acceptance passed** (2026-11-28): live with a scratch daemon: two tasks committed `src/lib.rs` back to back; their records kept `commit-01a2208c-da57` and `…dedb`, the commits of world v25 and v26, and `causal.jsonl` gained `world:25 -> task 1` and `world:26 -> task 2`; `world entity` named task 2 for v26. Unit tests seen failing first: the field round-trips and is absent when unset (an older record decodes), the runtime saves the id, `caused_by` prefers the commit id over the file match. UNVERIFIED live: the id reloaded after a restart (unit-covered by the record round trip; the reload path mirrors `committed`).

#### T-281: I-061 S3 — chat writes checked; who changed each block
- **Status**: ✅ done | **Priority**: high | **Area**: core (`read_base`), application (chat tools wrapper, chat service, world attribution, world facts, factory), protocol (`changed_by`), cli (world entity)
- **Desc**: [plan](../.agents/plans/2026-11-27-i061-s3-chat-check.md): `EntityCheckedRepository` refuses a conflicting `.rs` chat write (`MergeConflict`); `ChatPins.conflicts` from the daemon's world; `changed_by` from sessions, `outside`, and `caused_by` edges, in the facts line, `world.entity`, and the CLI.
- **Acceptance passed** (2026-11-27): live with a scratch daemon and a scripted chat turn: the turn read `src/lib.rs`, `fn a` was changed by hand while it held, its write was refused (`write_file error: Merge conflict: src/lib.rs - rust:src/lib.rs::a#function changed outside koteli since this task read src/lib.rs; read the file again and redo your edit on what it holds now`) and the hand edit stayed; `world entity` then showed `v23 outside koteli`, `v22 by task-…`, and, after a chat edit that went through, `v24 by chat <session>`. Unit tests seen failing first: refusal, a one-sided change, a non-`.rs` file, an unmoved file, attribution rules, the facts line, the CLI. Noted: the refusal's wording says "this task" (shared with task retry feedback); `a_conversation_survives_a_daemon_restart` failed once in a gate run on a journal lock still held and passed in 7 later runs (a timing flake, not changed here).

#### T-280: I-061 S2 — observing edits made outside koteli
- **Status**: ✅ done | **Priority**: high | **Area**: application (world service, factory, bootstrap), cli (world status)
- **Desc**: [plan](../.agents/plans/2026-11-27-i061-s2-observe-outside.md): `WorldService::observe`/`observe_all` record an `outside` version for tracked files whose entities differ; at daemon start and before each attempt; `world status` marks it.
- **Acceptance passed** (2026-11-27): live with a scratch daemon: at start it recorded `v20 (outside koteli): src/lib.rs`; after `src/auth/session.rs` was edited by hand, the next task's attempt recorded `v21 (outside koteli)`, and its worker got `const src/auth/session.rs::TTL (block changed at v21): STALE: review passed — … (v19) …, before the block changed at v21` with `STALE: Semantic World (1 definition's latest evidence predates its code)` in the header — the first `STALE` seen live. Unit tests seen failing first: only changed files and entities, untracked left alone, a deleted file, nothing changed no version, the CLI mark.

#### T-279: I-061 S1 — design observing outside edits, chat-turn checks, and commit ids
- **Status**: ✅ done | **Priority**: high | **Area**: docs (Semantic World)
- **Desc**: the [design](../docs/semantic/semantic-world.md#every-change-in-the-world-design-i-061): outside edits observed at start and before each fresh attempt, recorded as a `world.jsonl` version with commit `outside`; a chat turn's conflicting `.rs` write refused as a tool error; attribution (task, chat session, outside) instead of chat evidence; an optional `TaskRecord.commit` for exact `caused_by`.
- **Acceptance passed** (2026-11-27): the user accepted every recommendation. Evidence recorded: only pin-registry commits advance the world; chat commits get no check or evidence; task records keep no commit id; the records refuse unknown fields.

### I-060 A Context Compiler for worker context

#### T-278: I-060 S4 — the reviewer's context through the Context Compiler
- **Status**: ✅ done | **Priority**: high | **Area**: application (reviewer, factory)
- **Desc**: [plan](../.agents/plans/2026-11-27-i060-s4-review-context.md): `ReviewModel.context_window`; `ReviewModels::hints` (the factory: memory and world facts of the changed files, the world version); `compiled_hints` after the question: header, instructions, memory, world facts; one prompt sentence.
- **Acceptance passed** (2026-11-27): live with a scratch daemon and the stub on `src/auth/session.rs` with a criterion: the first review got `Compiled context at world v17 … (Semantic World)` and `UNKNOWN: Semantic World (src/auth/session.rs is not tracked yet)`; after a merged run, the next review got the header at v18, the project memory with run 1's decision, and `const src/auth/session.rs::TTL (block changed at v18): commit passed — …`, in that order after the question. Unit tests seen failing first: order and sources, a section past the budget and `UNKNOWN`, nothing sent when nothing to compile, the AGENTS.md test updated for the header.

#### T-277: I-060 S3 — the Semantic World section of compiled worker context
- **Status**: ✅ done | **Priority**: high | **Area**: core (section notes), agents (worker context), application (world facts, factory, bootstrap, world service)
- **Desc**: [plan](../.agents/plans/2026-11-27-i060-s3-world-facts.md): `world_facts` selects the target files' definitions (named first, then newest; 40) with their latest evidence, `STALE` when it predates the block, `UNKNOWN` when none or untracked; sections carry header notes; the factory reads the world service's entities and evidence; the header names its sections.
- **Acceptance passed** (2026-11-27): live with a scratch daemon and the stub: a worker's request carried `function src/lib.rs::a (block changed at v1): check passed — Semantic (task-…, v14)` between the memory and recent events; a task also targeting `src/extra.rs` got `UNKNOWN: Semantic World (src/extra.rs is not tracked yet)` in its header. Unit tests seen failing first: order, cap, staleness, the line forms, notes through the compiler, the worker message order and read gate. UNVERIFIED live: a `STALE` line (every live change to a definition was a task commit, whose own evidence is newest).

#### T-276: I-060 S2 — workers' hints through the Context Compiler
- **Status**: ✅ done | **Priority**: high | **Area**: core (context compiler), agents (worker context), application (factory, bootstrap)
- **Desc**: [plan](../.agents/plans/2026-11-27-i060-s2-compiled-context.md): `koteli_core::context::{budget, compile}`; `assemble_context` compiles instructions, code map, memory, and recent events after the files, with a `worker_context_header`; the factory passes the world version (the world service now built before it) and unreadable memory or journal as `UNKNOWN`.
- **Acceptance passed** (2026-11-27): live with a scratch daemon and the stub: a worker's first request began its hints with `Compiled context at world v12: 2814 of 65536 bytes …` (`world status`: v12); with `--context-window 20000` and a 24 KB `AGENTS.md`, `… 2027 of 20000 bytes …` and `Omitted: project instructions (budget)`, the file's text absent, the task merged. Unit tests seen failing first: budget rule and floor, order, whole-or-nothing, cut at whole lines with counts, `UNKNOWN`, the header, the worker message order. UNVERIFIED live: an `UNKNOWN` line (no store failed), a list cut at lines.

#### T-275: I-060 S1 — design the first compiled projection
- **Status**: ✅ done | **Priority**: high | **Area**: docs (Context Compiler)
- **Desc**: the [design](../docs/semantic/context-compiler.md#the-first-compiled-projection-design-i-060): a pure `koteli_core::context` compiler; one budget for optional sections (25 % of `context_window` at 4 bytes a token, else 64 KiB, at least 16 KiB); order: instructions, code map, memory, world facts, recent events; a header with the world version and `Omitted`/`UNKNOWN`/`STALE` lines; the reviewer as the second consumer; no config, persisted, or wire change.
- **Acceptance passed** (2026-11-27): the user accepted every recommendation (budget from the window; the order; the header and markers; the reviewer for S4). Evidence recorded: today's blocks and caps, the 4 MiB-only shared bound, memory and recent events not counted in it.

### I-059 Peer daemons, a log store, and durable inputs

#### T-274: I-059 S4c — `check_change` without waiting
- **Status**: ✅ done | **Priority**: high | **Area**: agents (check_change, worker observer), application (factory)
- **Desc**: [plan](../.agents/plans/2026-11-27-i059-s4c-async-check.md): `check_change {"wait": false}`; `BackgroundChecks` (one at a time, owned and aborted with the attempt); the result joins the next turn; an answer waits for a running check and a failure gets one more turn.
- **Acceptance passed** (2026-11-27): live on the scratch Rust project with the stub: the worker wrote an unclosed delimiter and started `check_change {"wait": false}` → "Check started …"; it answered at once; the worker waited ("answered while its background check ran … failed=true") and its next request carried `check_change result, started without waiting: cargo check failed … unclosed delimiter`; validation then failed the unfixed change. Found live: nothing (the stub needed a fix). Unit tests seen failing first: immediate answer, a second start refused, the result read without waiting and once, counted, cancelled with the attempt, a worker answering during a failing check gets one more turn. UNVERIFIED live: the task's `change_checks` count (unit-tested); a result joining a turn before an answer (only the answer path ran live).

#### T-273: I-059 S4b — steering asks that survive a restart
- **Status**: ✅ done | **Priority**: high | **Area**: core (checkpoint field, store methods), infrastructure (checkpoint store), agents (worker counter, resumed asks), application (steer, resumes, factory)
- **Desc**: [plan](../.agents/plans/2026-11-27-i059-s4b-steering.md): asks kept in `checkpoints/<task>.asks.jsonl` before they are sent; `WorkerCheckpoint.asks_taken`; `Resumes::prepare` copies the untaken asks to the retry before the original's checkpoint goes; the resumed worker gets them before its next turn.
- **Acceptance passed** (2026-11-27): live with a scratch daemon B and the stub holding the final turn: a peer task's worker steered with `ask "ASKMARK: use saturating_add…"`, B killed with SIGKILL → `<task>.asks.jsonl` (600) held the ask, the checkpoint `turns 1, asks_taken 0`; B restarted → it resumed the task itself (`asks=1`), the stub saw the ask in the resumed worker's request, the retry merged VERIFIED, and the files were removed. Found live and fixed: `prepare` handed over and removed the original's checkpoint, and its asks with it, before the factory read them, so the asks are copied to the retry in `prepare`. Unit tests seen failing first: store append/read/torn line/removal/0600, the worker counts only asks, a resumed worker's first turn and timeline carry the asks, untaken asks after `asks_taken`, a prepared retry keeps them after the original is gone.

#### T-272: I-059 S4a — idempotency keys
- **Status**: ✅ done | **Priority**: high | **Area**: protocol (envelope), infrastructure (idempotency store), application (coordinator, peer path), kotelid (handler), client, cli
- **Desc**: [plan](../.agents/plans/2026-11-27-i059-s4a-idempotency.md): `RequestEnvelope.idempotency_key`; `idempotency.jsonl` (24 h, 2,000, 0600, compacted at start); repeats wait for or get the first answer; `peer.run_task` verifies before its kept answer; `peer.delegate` keys and resends once on a dropped connection; `peer run --idempotency-key`.
- **Acceptance passed** (2026-11-27): live with two scratch daemons: `peer run b --idempotency-key live-k1 …` twice → one task on B and the identical report; B restarted, a third time → the same report from the kept answer, still one task; `live-k2` → a second task; `"bad key"` → exit 2; `idempotency.jsonl` mode 600. Unit and wire tests seen failing first: envelope round trip and old envelopes, key validation, store reload/expiry/bound/torn line, concurrent repeats once, failures and dropped tickets not kept, a restart, a keyed `conversation.send` over a real connection. UNVERIFIED: the resend after a dropped connection (no test or live run drops it).

#### T-271: I-059 S3 — reading a peer's work, and log-driven worker context
- **Status**: ✅ done | **Priority**: high | **Area**: application (peer reads, recent events, factory), agents (worker context), protocol, kotelid, client, cli
- **Desc**: [plan](../.agents/plans/2026-11-27-i059-s3-log-store.md): `peer.task`/`peer.events` (signed, the asker's tasks and their steps only) relayed by `peer.task_of`/`peer.events_of`; `peer task|events`; the `Recent events` worker block from the newest 2,000 journal records; a peer's error category kept on the asking side.
- **Acceptance passed** (2026-11-27): live with two scratch daemons: after `peer run`, `peer task b <id>` → `Merged` (exit 0), `peer events b` → the task's 21 records and `next cursor`; B's own chat task → "no task … of this peer" (exit 2). A third task on `src/lib.rs` showed its worker a `Recent events` block naming the earlier tasks' writes and completions. Found live and fixed: the pipeline records no `ChangeProposed`, so writes are read from `write_file`/`edit_file` tool calls; one read of 500 records missed the task, so reads page until 200 match. Unit tests seen failing first: selection and bounds, the worker message order and read gate, asked tasks and their steps, error categories, CLI text.

#### T-270: I-059 S2 — paired peers delegating a task
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (node keys, peers), application (peer service, pipeline entry, errors), protocol, kotelid, client, cli; new dependency `ed25519-dalek` (accepted)
- **Desc**: [plan](../.agents/plans/2026-11-27-i059-s2-peers.md): `node.ed25519`; `PeerRequest` signing and checks; `peers.json` with trust-on-first-use binding; `peer.run_task` (TCP handler, token label) through `CodingTaskPipeline::run_for_peer`; `peer.delegate`; `pair --peer`, `peer add|list|run`; a `PermissionDenied` error category. Labels are `peer-<name>` (labels allow no `:`).
- **Acceptance passed** (2026-11-27): live with two scratch daemons (B with the stub model): `pair --name a --peer` on B; `peer add` on A (`peers.json` 600, `peer list` without the token); `peer run b --target src/lib.rs -- Touch it from a peer.` → B merged the task VERIFIED under session `peer:node-…` and A printed B's report naming it; B bound A's key to `peer-a`. Refused live, each named on both sides: a non-peer token, a request addressed to another node, and A's new key after its identity was rotated. Unit tests for keys, signing and each refusal (forged body, replay, age), binding, the store, the wire, and the CLI, each seen failing first. Also freed 13 GB by removing `target/debug/incremental` when the disk filled.

#### T-269: I-059 S1 — design peers, the log store, log-driven context, and durable inputs
- **Status**: ✅ done | **Priority**: high | **Area**: MCP / distributed (design)
- **Desc**: [design](../docs/mcp/architecture.md#peers-log-store-and-durable-inputs-design-i-059): pairing through I-047 tokens and `peers.json`; Ed25519 signatures (`ed25519-dalek`), replay-protected; `peer.run_task`, `peer.task`, `peer.events`; a `Recent events` worker block; idempotency keys, persisted mailboxes, async `check_change`.
- **Acceptance passed** (2026-11-27): the user accepted every decision, including the new `ed25519-dalek` dependency; docs checks pass.

### I-058 Node identity, signed capability grants, and a Firecracker sandbox

#### T-268: I-058 S3 — the Firecracker sandbox for checks; close I-058
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (firecracker runner, validation), application (config, bootstrap)
- **Desc**: [plan](../.agents/plans/2026-11-27-i058-s3-firecracker.md): `missing`, `FirecrackerRunner` (tar image by hand, config with the hex command, the serial contract), the pipeline's microVM route for checks and captured output, `[validation] sandbox = "firecracker"`, `[firecracker]`, the start-up refusal; the sandbox error now reads "sandboxed validation". Also repaired two `CHANGELOG.md` headings an earlier edit had run into their first entry.
- **Acceptance passed** (2026-11-27): live on this host (no KVM, no `firecracker`): the daemon exited 1 with `[validation] sandbox = "firecracker" cannot run here: the firecracker binary (firecracker) was not found; /dev/kvm is absent or not readable and writable (KVM); the rootfs … does not exist`. Unit tests with a scripted stand-in for detection, a passing and a failing check, a boot without an exit code, the tar image, the pipeline's route (nothing run on the host), and the config, each seen failing first. UNVERIFIED: a real microVM run.

#### T-267: I-058 S2 — node identity and signed grants
- **Status**: ✅ done | **Priority**: high | **Area**: core (authority), infrastructure (node identity, enforcer, validation), application (grants, factory, bootstrap, config, status), protocol, kotelid, client, cli
- **Desc**: [plan](../.agents/plans/2026-11-27-i058-s2-signed-grants.md): `node.json`/`node.key`; `SignedGrant` (hex token: no encoding crate in core; `getrandom` added to infrastructure from the workspace); enforcer verification; `KOTELI_GRANT` to host-run checks with redaction; `grant.verify`, `koteli-cli grant check`, node in status.
- **Acceptance passed** (2026-11-27): live with the stub: `status` showed `Node | node-… (rank 0)`; `node.key` 600; a project test captured `KOTELI_GRANT` during the task's checks; `grant check` → `Valid grant … grants read:**, write:src/lib.rs, network`; the same token with `write:**` added → `Not valid: mac does not match`, exit 5; `hello` → `not a grant token: not hex`; the token absent from `task status` and the daemon log; a restart kept the node and the grant still verified. Unit tests for identity, signing and each refusal, the enforcer, the env and redaction, the registry, the wire, and the CLI, each seen failing first.

#### T-266: I-058 S1 — design node identity, signed grants, and the Firecracker sandbox
- **Status**: ✅ done | **Priority**: high | **Area**: security model (design)
- **Desc**: [design](../docs/core/security-model.md#node-identity-signed-grants-and-firecracker-design-i-058): `node.json` and `node.key`, `[node] rank`; `SignedGrant` with keyed BLAKE3 (no new dependency; ed25519 when peers verify, I-059); checked by the enforcer, carried as `KOTELI_GRANT`, `koteli-cli grant check` over `grant.verify`; `[validation] sandbox = "firecracker"` refused without the binary and KVM.
- **Acceptance passed** (2026-11-27): the user accepted every decision; docs checks pass.

### I-057 Scheduler domains, priority scoring, and deadlock detection

#### T-265: I-057 S4 — the wait-for graph and deadlock guard; close I-057
- **Status**: ✅ done | **Priority**: high | **Area**: core (scheduler, runtime), application (task service), protocol, kotelid, client, cli
- **Desc**: [plan](../.agents/plans/2026-11-27-i057-s4-deadlock-guard.md): `Wait`/`WaitKind`, `waits()`, `guard_against_deadlock` (also on a full scheduler, found by the runtime test), `take_deadlocks` failed through the invariant path; `task.waits` and `koteli-cli task waits`.
- **Acceptance passed** (2026-11-27): live with a held worker and `[scheduler.domains] "root" = 1`: idle → `No task waits.`; while `src/a.rs` was held, a second `src/a.rs` task `waits on … (write)` and a `src/b.rs` task `(domain)`; afterwards `No task waits.` Unit tests for each wait kind, an injected cycle broken once at its youngest, a long chain, the runtime failing it with `deadlock: a waits on b waits on a`, the wire shape, and the CLI, each seen failing first. UNVERIFIED live: the cycle-breaking.

#### T-264: I-057 S3 — the priority score
- **Status**: ✅ done | **Priority**: high | **Area**: core (scheduler, runtime snapshot), application (task summaries), protocol, cli
- **Desc**: [plan](../.agents/plans/2026-11-27-i057-s3-priority-score.md): `ScoreParts` replace the priority-and-hours formula; the snapshot carries queued scores; `TaskSummary.score` and the `Score` row.
- **Acceptance passed** (2026-11-27): live with `workers = 1` and a held worker: tasks on `src/a.rs` (held), `src/b.rs`, `src/c.rs`, then high-risk `src/auth.rs`, queued in that order; `task status` of the queued auth task showed `Score | 155150: priority 155000, risk 150`; the workers started a, auth, b, c. Unit tests for each part and the order, and the wire shape, each seen failing first.

#### T-263: I-057 S2 — domains and their limits
- **Status**: ✅ done | **Priority**: high | **Area**: core (scheduler), application (config, bootstrap)
- **Desc**: [plan](../.agents/plans/2026-11-27-i057-s2-domain-limits.md): `domain_of`, `DomainLimits`, the domain wait beside write waits, `[scheduler] domain_limit` and `[scheduler.domains]`.
- **Acceptance passed** (2026-11-27): live with a stub copy holding every worker 15 s and `[scheduler.domains] "root" = 1`: tasks on `src/a.rs`, `src/b.rs` (both `root`), and `docs/a.md` started 1 s apart; `docs/a.md` held beside `src/a.rs`, `src/b.rs` started 1.1 s after `src/a.rs` ended; the daemon logged `the task waits: its domain is full … domain=root limit=1`. Unit tests for the cap, the default and a named cap, the family and yielding exemptions, and the config, each seen failing first.

#### T-262: I-057 S1 — design domains, limits, the priority score, and the deadlock guard
- **Status**: ✅ done | **Priority**: high | **Area**: scheduler (design)
- **Desc**: [design](../docs/core/scheduler.md#domains-scoring-and-deadlock-design-i-057): domains from `area_of`; `[scheduler] domain_limit` and `[scheduler.domains]`; a score of priority, waiting, depth, dependents, risk, and deadline parts; a wait-for graph whose cycle guard is unit-tested only (no cycle can form among scheduled tasks), with `koteli-cli task waits`. Documents the two Not Yet Documented rows (now Design).
- **Acceptance passed** (2026-11-27): the user accepted every decision; docs checks pass.

### I-056 Definition-level consistency and interaction routing

#### T-261: I-056 S5 — the deterministic interaction router; close I-056
- **Status**: ✅ done | **Priority**: high | **Area**: application (router, chat turn, config, bootstrap, world)
- **Desc**: [plan](../.agents/plans/2026-11-27-i056-s5-router.md): `router::route`; a `Routing:` guidance note after the project instructions; a notice after the turn; `[router] mode`; `decide` withholds writing and shell tools from a `new_task` turn (the user's choice over a daemon-made delegation).
- **Acceptance passed** (2026-11-27): live with a stub copy logging chat requests: "what does src/math.rs do?" → `Routing: answer (asks a question)`; "Fix add so it saturates. TARGETS: src/math.rs" → `Routing: new_task with targets src/math.rs (names add, src/math.rs and asks to fix)`; "fix the build" → `answer` (names nothing); the notice stored in the conversation; under `decide` the `new_task` turn had `read_file` and `run_coding_task` but no `write_file` and delegated (merged), while a question kept `write_file`. Unit tests for routing, guidance order (a reversed order found by the test), decide's permissions, and config, each seen failing first.

#### T-260: I-056 S4 — consistency levels at commit
- **Status**: ✅ done | **Priority**: high | **Area**: core (workflow, agent profile), infrastructure (workflow, agent profiles), application (config, bootstrap)
- **Desc**: [plan](../.agents/plans/2026-11-27-i056-s4-consistency-levels.md): `ConsistencyLevel`; `[consistency] level`; profile `consistency` (an unknown value ignored with a warning, not a failed load: a parse failure would drop every profile); the workflow's merge path per level.
- **Acceptance passed** (2026-11-27): live with the held-worker race: `strong`, an edit to `first` while `last`'s task was held → attempt 1 `retried` (`writes_unchanged`, "At consistency strong a moved file is never merged."), attempt 2 committed; `eventual`, an edit inside `last` → merged on attempt 1 (`rebased … at consistency eventual`); `causal`, the same edit → `entities` refusal, then committed. Unit tests for the config, the profile key, and each level in the workflow (and the override), each seen failing first.

#### T-259: I-056 S3 — rebase across world versions
- **Status**: ✅ done | **Priority**: high | **Area**: core (world clock, runtime timing, workflow proposal), infrastructure (workflow), application (world service, bootstrap, task conversion), protocol, cli
- **Desc**: [plan](../.agents/plans/2026-11-27-i056-s3-rebase-versions.md): `WorldClock`; `AttemptTiming.world_version` (optional, record version 1); `Proposed.world_version`; the `rebased` check names both versions; `TaskAttempt.world_version` and the `task status` line.
- **Acceptance passed** (2026-11-27): live with the stub: a task on `src/other.rs` made v1; a task on `src/lib.rs` (changing `last`) was held while another task on `src/other.rs` made v2 and `first` was edited by hand; the held task merged with `rebased … (read at world v1, merged onto v2)`, its attempt line ended `read at world v1`, and the evidence recorded it at v3. Unit tests for the runtime's recording, the clock (commits, restart), the rebase message (with, without a version, without a world), and the wire line, each seen failing first.

#### T-258: I-056 S2 — semantic locks and the scheduler
- **Status**: ✅ done | **Priority**: high | **Area**: core (scheduler), application (lock finder, bootstrap)
- **Desc**: [plan](../.agents/plans/2026-11-27-i056-s2-semantic-locks.md): `DefinitionLocks` asked once per task; disjoint definition locks on one file do not conflict; `ProjectDefinitionLocks` from names in the description.
- **Acceptance passed** (2026-11-27): live with a stub copy holding every worker write for 15 s: two `ask`s on `src/lib.rs` naming `first` and `last` held at once (starts 0.8 s apart) and both merged; naming `last` twice, the second worker started 0.3 s after the first ended. Unit tests for the scheduler rule (disjoint, shared, whole, directory) and the finder (names, `Owner::method`, test code, outside paths), each seen failing first.

#### T-257: I-056 S1 — design locks, rebase versions, consistency levels, and the router
- **Status**: ✅ done | **Priority**: high | **Area**: consistency model, interaction routing (design)
- **Desc**: [definition-level consistency design](../docs/core/consistency-model.md#definition-level-consistency-design-i-056) and [deterministic router design](../docs/semantic/interaction-routing.md#deterministic-router-design-i-056).
- **Acceptance passed** (2026-11-27): the user accepted every decision: locks from definitions named in the description (whole file otherwise, in memory); the scheduler rule; `AttemptTiming.world_version`; `[consistency] level` with a profile override; the router advising by default (`decide`, `off` by config). Docs checks pass.

### I-055 Semantic World core

#### T-256: I-055 S5 — project memory linked to definitions; close I-055
- **Status**: ✅ done | **Priority**: high | **Area**: core (memory), application (memory linking, factory retrieval, code graph), protocol, cli
- **Desc**: [plan](../.agents/plans/2026-11-27-i055-s5-memory-entities.md): `MemoryItem.entities`; decisions from commit evidence, failures from `path.rs:<line>` locations; retrieval of items about definitions a target uses from a one-hop dependency; `memory list` shows them; compiler gutter lines dropped from statements (found live).
- **Acceptance passed** (2026-11-27): live with the stub: a task on `src/math.rs` failing with `mismatched types --> src/math.rs:2:5` recorded failures `· about add`; the worker of a task on `src/app.rs` (which calls `add`) received them in its `Project memory`; a task on `src/other.rs` (which uses only `sub`) received none. Unit tests for location parsing, linking, retrieval by definition, old items without the field, the wire shape, the CLI, and gutter lines, each seen failing first.

#### T-255: I-055 S4 — the commit check over touched definitions
- **Status**: ✅ done | **Priority**: high | **Area**: core (world, workflow), infrastructure (workflow), application (world service, bootstrap)
- **Desc**: [plan](../.agents/plans/2026-11-27-i055-s4-commit-check.md): `EntityConflicts` over the three versions of a moved file; the soft `entities` check refuses the merge; agreed instead of recording versions at task start.
- **Acceptance passed** (2026-11-27): live with a stub copy that held the worker's write while I edited the project: an edit to `first` while the task touched `last` → one attempt, committed with `rebased`, both edits landed; an edit to `last` → attempt 1 `retried` with `writes_unchanged` and `entities` ("rust:src/lib.rs::last#function changed outside koteli since this task read src/lib.rs"), attempt 2 committed on the current file (the hand edit kept), the refusal kept as evidence with `triggered_by`. Unit tests for the world's conflict detection and the workflow's refusal and merge, each seen failing first.

#### T-254: I-055 S3 — the evidence store and causal edges
- **Status**: ✅ done | **Priority**: high | **Area**: core (world, memory), infrastructure (world store, memory store), application (world service, record stores), protocol, cli
- **Desc**: [plan](../.agents/plans/2026-11-26-i055-s3-evidence.md): evidence from finished task records; `caused_by` (matched by files, the user's choice), `verified_by`, `triggered_by`, `supersedes`; `evidence.jsonl` and `causal.jsonl` v1; `world entity` shows them.
- **Acceptance passed** (2026-11-26): live with the stub: a task whose test always failed, then one whose first attempt failed (a flag the test consumes) and second passed; `koteli-cli world entity src/lib.rs` listed the failed and passed checks per attempt, the commit, `triggered_by` for each retry, `verified_by` for the passing checks, `world:1 caused_by` the merged task; `causal.jsonl` held the merged task's decision `supersedes` the first task's failure. Unit tests for derivation, matching and claiming, supersession pairs, the store, the wire shape, and the CLI, each seen failing first.

#### T-253: I-055 S2 — world versions and entities
- **Status**: ✅ done | **Priority**: high | **Area**: core (world, commit hook), infrastructure (world store), application (world service), protocol, kotelid, client, cli
- **Desc**: [plan](../.agents/plans/2026-11-26-i055-s2-world-versions.md): a `WorldObserver` on every commit; `world.jsonl` and `entities.json` v1; file and Rust-symbol entities with blocks; `world.status`, `world.entity`, `koteli-cli world`.
- **Acceptance passed** (2026-11-26): live with the stub on a scratch daemon: v0 before any commit; task 1's commit → v1 with `file:src/lib.rs`, `add`, `sub`; a hand edit of `add` listed `add` and the file `changed since`; task 2's commit → v2 changing only the file and `add` (`sub` stayed v1); an id narrowed the view; a missing file exited 2 with the reason; a restart kept v2. Unit tests for ids and blocks, versioning, renames, deletes, the hook (task and chat, not refused), the store, the wire shape, and the CLI, each seen failing first.

#### T-252: I-055 S1 — design the Semantic World core
- **Status**: ✅ done | **Priority**: high | **Area**: semantic world (design)
- **Desc**: [Semantic World core (design)](../docs/semantic/semantic-world.md#semantic-world-core-design): a world version per commit; file and Rust-symbol entities with blocks and versions; an evidence store; four causal edge kinds; a commit-time entity check; memory items linked to entities; `world.status`, `world.entity`, `koteli-cli world`.
- **Acceptance passed** (2026-11-26): the user accepted all four decisions (the commit check refuses and retries; the memory `entities` field and the CLI and RPCs added); docs checks pass.

### I-054 Project memory

#### T-251: I-054 S4 — superseding and trimming the project memory; close I-054
- **Status**: ✅ done | **Priority**: medium | **Area**: core (memory), infrastructure (memory store), application (recording)
- **Desc**: [plan](../.agents/plans/2026-11-26-i054-s4-memory-consolidation.md): a merged decision supersedes earlier items whose files it covers (a superset too); trimming past 500 drops superseded, then stale, then oldest; a merged sub-task records no decision (found live).
- **Acceptance passed** (2026-11-26): live with the stub: a failure on `src/lib.rs`, then a task merging `src/lib.rs` and `src/extra.rs` (two coordinated steps) listed one `decision · verified — src/extra.rs, src/lib.rs` and the failure `superseded, stale`; before the sub-task fix, each step also listed a decision of its own. Unit tests for superset supersession, stale-first trimming (store and recording at the limit), and sub-task decisions, each seen failing first.

#### T-250: I-054 S3 — the project memory in a worker's context
- **Status**: ✅ done | **Priority**: medium | **Area**: core (memory retrieval), agents (worker context), application (factory, bootstrap), infrastructure (check messages)
- **Desc**: [plan](../.agents/plans/2026-11-26-i054-s3-memory-retrieval.md): `relevant` and `render` in core; `worker_project_memory` after the code map; the factory reads the memory, the graph's dependents, and hashes per attempt; a failed `cargo test` message keeps the harness's `failures:` lines (agreed in the same PR).
- **Acceptance passed** (2026-11-26): live with a stub copy that logs what workers receive: task 1 (failing test) recorded one failure naming `tests::add_works` and its `left: 4 / right: 5` (before the thread-id fix, four, one per attempt); its workers saw no memory; every attempt of task 2 on the same file received a `Project memory` block with that failure. UNVERIFIED: whether a real model changes its attempt because of it (the stub is scripted). Unit tests for retrieval, bounds, one-line statements, thread ids, the worker message, the factory (dependents, read gate), and the cargo message, each seen failing first.

#### T-249: I-054 S2 — the project memory store, recording, and `memory list`
- **Status**: ✅ done | **Priority**: medium | **Area**: core (memory), infrastructure (memory store), application (recording, listing), protocol, kotelid, client, cli
- **Desc**: [plan](../.agents/plans/2026-11-26-i054-s2-memory-store.md): items from finished task records, `memory.jsonl` v1, supersession, `memory.list` and `koteli-cli memory list`; the old `MemoryLayer` trait removed (agreed).
- **Acceptance passed** (2026-11-26): live with the stub on a scratch daemon: a task whose test failed recorded `failure · unverified … Tests failed`; after a hand fix it listed `stale`; a second task on `src/lib.rs` merged and listed `decision · verified`, the failure `superseded, stale`; `--file src/other.rs` listed none; `--output json` one item per line; a restart kept both items once. Unit tests for derivation, store, recording, listing, CLI, and the wire shape, each seen failing first.

#### T-248: I-054 S1 — design the project memory
- **Status**: ✅ done | **Priority**: medium | **Area**: semantic memory (design)
- **Desc**: [project memory (design)](../docs/semantic/semantic-memory.md#project-memory-design): failure, decision, and unknown items recorded by the daemon from task outcomes with per-field provenance; statuses verified, unverified, stale, superseded; `memory.jsonl` per project; retrieval by targets and their code-graph neighbours (8 items, 2 KB); a `Project memory` block for workers; `koteli-cli memory list` over `memory.list`.
- **Acceptance passed** (2026-11-26): the user accepted all three decisions, workers only, and the CLI and RPC; docs checks pass.

### Real-model check on Kilo's free models

#### T-247: live check of I-052 and I-053 on Kilo's free gateway, and the fixes it found
- **Status**: ✅ done | **Priority**: medium | **Area**: agents (briefs), application (planner and reviewer answers), live check
- **Desc**: asked for by the user 2026-11-25 ("test using my koteli kilo free model"). A scratch `kotelid` with a scratch home whose profiles use Kilo's free `nvidia/nemotron-3.5-lightning:free` (small) and `nvidia/nemotron-3.5-super-vl:free` (heavy); the key exported from the user's `~/.koteli/.env` into the daemon only, never printed. The user's `bench-kilo-mini` model (`cohere/north-mini-code:free`) no longer exists on Kilo (404).
- **Acceptance passed** (2026-11-25): Tester: after the brief fix, the real model wrote three correct integration tests for a high-risk `src/auth.rs` change, `VERIFIED`, one commit (before the fix it spent its budget trying to change `src/auth.rs` and kept going after its tests passed). Split steps: after the scope line, a three-file Markdown task merged every step (before, one step spent its budget on its siblings' files). Capabilities: a Python target routed `snake, routed from build: needs python`, correct change, `VERIFIED`. Context re-route: a 3,400-token `low-risk` window filled after three calls and the attempt continued on `build` (32,000) from its checkpoint, `VERIFIED`. Planner: its answer was truncated at 1,024 tokens (fixed to 8,192), then took longer than the gateway's 20 s wait, so no live Planner answer was seen. Reviews were skipped (truncated) before the cap fix. Chat turns twice edited files themselves instead of delegating. Unit tests for each fix, seen failing first.

### I-053 Finish the model router

#### T-246: I-053 S5 — non-Rust dependents in the complexity score
- **Status**: ✅ done | **Priority**: medium | **Area**: application (factory), docs
- **Desc**: `non_rust_dependents` globs the project's files of the non-Rust targets' languages (at most 2,000, each at most 256 KB), runs the reference scanner (`reference_coupling::references`) for imports of those targets, and counts the importing files not among the targets as dependents, beside the code graph's Rust dependents.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid` on a project where `lib/shop/cart.rb` and `lib/shop/order.rb` `require_relative 'price'`: delegating `lib/shop/price.rb` showed `Complexity | 0.10 fast: files 1 (+0.02), dependents 2 (+0.03), new work 1 (+0.05)`, `VERIFIED`, merged. Unit test, seen failing first: Ruby importers counted, a target never its own task's dependent, Rust targets skipped, the factor in the score. UNVERIFIED: the scan's time on a large repository (bounded by the file limit).

#### T-245: I-053 S4 — spend-driven escalation
- **Status**: ✅ done | **Priority**: medium | **Area**: application (factory), docs
- **Desc**: before a retry (`retry_feedback` set), `escalate_for_spend` reads the rejected attempt's usage and the least left under the task's budgets; when its cost is at least half of what was left before it, the escalation chain walks one more link (`spend_escalations`), and when the attempt's own tokens priced at the next model exceed what is left, the attempt is refused (`CannotAffordRetry`, a `BudgetRefusal`).
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid`, profiles `build` (`stub-build`, $100,000 per million tokens, `escalate = "mid"`, `budget-usd = 5`) → `mid` → `top`, a stub reviewer that found the first change unmet: run 1 logged `the rejected attempt spent half of what was left; escalating its retry … spent=$4.5000 of=$5.0000 from="stub-build" to="stub-top"`, attempt 2 `committed` on `stub-top` (skipping `mid`), review `passed`, `VERIFIED`; run 2 with `stub-top` priced out of reach refused attempt 2 as `failed (budget)` with `the spend budget has $0.5000 left, less than another attempt on stub-top would cost …`. The first live run found a bug, fixed with a regression test seen failing first: the estimate repriced the review's call too, overstating the cost ($1.50 for fractions of a cent) and stopping a retry it could afford. Unit test, each branch seen failing first: light spend keeps the chain, heavy spend escalates one more link, an unaffordable estimate refuses as a budget failure.

#### T-244: I-053 S3 — the Specialized tier (capabilities)
- **Status**: ✅ done | **Priority**: medium | **Area**: core (profile, vocabulary), infrastructure (agents.toml), application (factory routing), docs
- **Desc**: agreed by the user 2026-11-25. `AgentProfile.capabilities` from `agents.toml` (`vision`, `long-context`, language names; unknown ones ignored with a warning); `task_needs` reads images, declared languages, and target size against half the routed window; `capability_route` moves an attempt whose routed profile lacks a need to the cheapest declared profile with them all (over a cost route, under a context-window move), recorded in `plan.routed`.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid`, a stub profile `snake` (`capabilities = ["python"]`, model `stub-python`) beside `build`: a delegated `tools/fmt.py` logged `routing the attempt to a profile with the capabilities it needs … from=build to=snake needs=python`; `task status` showed `Routed | snake, routed from build: needs python; snake (stub-python) has it`; the stub logged `worker writes ['tools/fmt.py'] on stub-python`; `VERIFIED`, merged. Unit tests, each seen failing first: the routing (python, long-context, an undeclared language, a profile that has it), the loader (normalized, deduplicated, unknown ignored), the vocabulary. One application test failed once right after a sabotage restore and passed in three clean runs (unexplained, noted). UNVERIFIED: `vision` live (no image target in the check).

#### T-243: I-053 S2 — re-route on a full context window
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure (HTTP errors), agents (worker), core (runtime, agent trait), application (factory), protocol (route line), docs
- **Desc**: agreed by the user 2026-11-25. A provider's `context_length_exceeded` maps to `LLMError::ContextOverflow`, which the worker keeps typed; on it, with a checkpoint, the runtime asks `BehaviorFactory::reroute_for_context` and queues the task again at once, continuing, once per task; the factory picks the declared profile with the next larger `context-window` and routes the continued attempt there (`plan.routed`). The route line now reads `routed from` (it can go up as well as down).
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid` and a stub that answered the worker's second call on `stub-small` with HTTP 400 `context_length_exceeded`: the log showed `moving the attempt to a larger context window … from=build to=big window=8000 larger=200000`, `task model routed … profile="big" … model=stub-big`, `code worker resumes an interrupted attempt … turns=1 files=1`; `task status` showed `Routed | big, routed from build: context window full on stub-small (8000 tokens); continued on big (200000 tokens)` (before the wording fix: `down from`), attempt 1 `retried` on `stub-small`, attempt 2 `committed` on `stub-big`, `VERIFIED`. Unit tests, each seen failing first: the HTTP mapping (code and type; another invalid request unchanged), the runtime continuing once (and failing without a larger window or on a second overflow), the next larger window. UNVERIFIED: a real provider's error body.

#### T-242: I-053 S1 — design the router's missing parts
- **Status**: ✅ done | **Priority**: medium | **Area**: model router (design)
- **Desc**: [finishing the router (design)](../docs/operations/model-router.md#finishing-the-router-design): evidence (three routing inputs; no capabilities; a full window ends the attempt; attempts are measured and resumable; complexity sees Rust only), options and recommendations per gap.
- **Acceptance passed** (2026-11-25): the user accepted the order R1 (re-route on a full context window), C1 (`capabilities`), S1 (spend-driven escalation), N1 (non-Rust references), the `capabilities` key and vocabulary, and recording every move in `StoredRoute.reason` with no schema change; docs checks pass.

### I-052 Specialist agent roles

#### T-241: I-052 S4 — the Domain Lead
- **Status**: ✅ done | **Priority**: medium | **Area**: core (plan, policy, staging), agents (coordinator), application (factory), infrastructure (workflow), docs
- **Desc**: the [plan](../.agents/plans/2026-11-25-i052-s4-domain-lead.md): `execution_plan::by_area` turns a plan of four or more implementer steps across two or more areas into one step per area (order between areas kept, loops stay flat, a Tester last; reason `N domain leads`); the root coordinator marks area steps (`StagingRegistry::lead`), whose plan comes from `compile_area_step` (coordinate on a complete coupling with two or more steps, reason `a domain lead`; else Single; never the gateway); a lead registers its dependencies for its children (`inherit`), and staged bases use `staged_for`.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid` and the stub on a two-crate workspace (four uncoupled `.rs` targets): root plan `2 steps: [crates/a/src/x.rs, crates/a/src/y.rs] [crates/b/src/w.rs, crates/b/src/z.rs]; because: 4 separable groups, 2 domain leads`; each lead's `task status` plan `2 steps: … ; because: a domain lead`; leaves Single; every coordinator reconciled 2 children; TypeCheck/Lint/Tests passed, `VERIFIED`, one commit of the four files. Unit tests, each seen failing first: area grouping (order kept, three steps, one area, a loop, Tester last), the area-step decision (complete and several, unknown coupling, one cycle), inheritance in the staging registry; the JVM/Ruby grouping test now checks each area's plan. UNVERIFIED: an order between areas live (unit-tested).

#### T-240: I-052 S3 — the Planner
- **Status**: ✅ done | **Priority**: medium | **Area**: core (gateway answer, plan), application (gateway, factory), docs
- **Desc**: agreed by the user 2026-11-25. The policy gateway asks on the `planner` profile when declared; its JSON answer may carry `before: [[a, b]]`, parsed as pairs; `execution_plan` reorders an accepted answer's steps by them (Kahn's order, original order among ready steps) when a pair names two different steps and none loops, adding `after` and the reason `the planner ordered the steps`.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid` and a stub planner (`[agent.planner]` on model `stub-planner`) for three Markdown targets the analysis cannot couple: the stub logged `planner orders docs/c.md before docs/a.md`; `task status` showed `3 steps: [docs/b.md] [docs/c.md] [docs/a.md] after 2; because: 3 separable groups, the LLM gateway grouped the targets, the planner ordered the steps`; `docs/a.md` staged after `docs/c.md`; `VERIFIED`, merged; the usage log and task record show the gateway call on `stub-planner`. Unit tests, each seen failing first: ordering by an accepted answer; a loop, an unknown target, no pairs, or a doubted (high-uncertainty) answer order nothing; parsing `before` and refusing a three-element pair. UNVERIFIED: a real model's `before` answers.

#### T-239: I-052 S2 — the Tester
- **Status**: ✅ done | **Priority**: medium | **Area**: core (policy, plan), agents (coordinator brief), application (delegation, factory, config), docs
- **Desc**: the [plan](../.agents/plans/2026-11-25-i052-s2-tester.md): the delegation adds `<crate>/tests/koteli_<id8>.rs` to an elevated or high-risk task in a library crate (`[tester] enabled`, default on); the policy runs a `tests/koteli_*.rs` target as the last step, `after` every other (reason `a tester step`); its brief makes it the Tester; it runs on the `tester` profile when declared.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid`, the stub model, and a crate whose `src/auth.rs` is high risk: the log showed `the task gets a Tester step … test_file="tests/koteli_01a210dd.rs"`; `task status` showed `2 steps: [src/auth.rs] [tests/koteli_01a210dd.rs] after 1; because: one writable target, a tester step`, `TypeCheck`, `Lint`, `Tests` passed, `VERIFIED`, `Merged`; the commit held `src/auth.rs` and the Tester's test, which `cargo test` then ran (1 integration test passed). Unit tests, each seen failing first: the Tester step's place in the plan (alone and after an ordered chain; other `tests/` files unchanged), which tasks get a Tester file (high, nested crate; not low risk, binary-only, or non-Rust), the brief, the tester-step test, the config key. UNVERIFIED: a real model's tests (the stub wrote a fixed one), and the `tester` profile routing live (unit-tested).

#### T-238: I-052 S1 — design specialist roles
- **Status**: ✅ done | **Priority**: medium | **Area**: orchestration (design)
- **Desc**: [specialist agent roles (design)](../docs/core/adaptive-orchestration.md#specialist-agent-roles-design): evidence (two authority roles; review is a pipeline stage; nothing writes tests; the gateway is a planner in all but name; ordered steps give a place to run after the implementation; nesting is bounded), options per role, T1/P1/D1 recommended.
- **Acceptance passed** (2026-11-25): the user accepted all four decisions (Tester as a final plan step, then the gateway as Planner with `before`, then a nested coordinator per crate as Domain Lead) and the Tester on by default; docs checks pass.

### I-051 Runtime robustness

#### T-237: I-051 S5 — OCI isolation under Podman; repository operations decided
- **Status**: ✅ done | **Priority**: medium | **Area**: security (sandbox), docs
- **Desc**: the user chose to verify Podman live and to record repository operations in a container as not needed (they run no project code; everything that does already runs in the container). The user installed Podman 6.2.0; no code change was needed.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid` (`[agent_shell] mode = "oci"`, `[agent_sandbox] runtime = "podman"`, `[validation] sandbox = "oci"`, an image from `rust:1-slim` with clippy): the daemon logged `validation builds in the OCI sandbox`; the chat's `bash` returned `1000`, `Cargo.toml src`, only `lo`, `touch: cannot touch '/probe': Read-only file system`, and `no-dns`; a delegated task ran `TypeCheck` 584 ms, `Lint` 664 ms, `Tests` 956 ms, was `VERIFIED` and committed; Podman's events listed the `koteli-…` containers from the image and `podman ps -a` none left. Found: rootless Podman keeps images per user, so a daemon under another `HOME` refuses the image (documented; the check pointed `XDG_DATA_HOME` at the user's store).

#### T-236: I-051 S4b — build ordered plan steps
- **Status**: ✅ done | **Priority**: medium | **Area**: core (policy, plan, staging, repository, runtime), agents (coordinator), application (factory), infrastructure (workflow), protocol, docs
- **Desc**: the [plan](../.agents/plans/2026-11-25-i051-s4b-ordered-steps.md): coupled groups split into layers by call direction (Tarjan SCCs, cycles whole; only on a complete analysis coupling, never the gateway's undirected edges), so an orderable single group now runs as a coordinator; steps carry `after`, become child-task `dependencies` (the runtime now accepts sibling dependencies only), and get notes in their briefs; a waited-on step is deferred (`StagingRegistry::defer`: hard check failures become `skipped`, "deferred to the split task's combined check"); a waiting step's worker and workflow read through `StagedBase` (earlier steps' staged files over the project), validated with its scope widened to them; `after` in `TaskPlan` (wire) and `StoredPlan` (record), shown as `[src/lib.rs] after 1`.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid` and the stub model on `src/lib.rs` calling `src/parser.rs`: `task status` showed `small-multi-agent (coordinator), 2 steps: [src/parser.rs] [src/lib.rs] after 1; because: 2 ordered steps`; the log showed step 2 submitted with `waits_for=1`, dispatched only after `change staged for the parent task … files=1`, `worker reads the changes its earlier steps staged … files=1`, both steps `Merged`, and `coordinator reconciled … completed=2 staged_files=2`, one commit. Two earlier live runs found two bugs, each fixed with a regression test seen failing first: the runtime refused child dependencies, and the waiting step's validation called the staged file an out-of-scope write. Unit tests, each seen failing first: layering (diamond, cycle, chain), the decision and plan, the coordinator's dependencies, notes and deferral, `StagedBase`, the workflow on the staged base and the deferral, sibling-only dependencies, the plan line and record field. UNVERIFIED: whether ordered steps succeed more often with a real model (no benchmark run), and the deferral live (the scratch project has no `Cargo.toml`, so no check ran).

#### T-235: I-051 S4 — design ordered plan steps
- **Status**: ✅ done | **Priority**: medium | **Area**: orchestration (design)
- **Desc**: [ordered plan steps (design)](../docs/core/adaptive-orchestration.md#ordered-plan-steps-design): evidence (coupled targets merged by union-find, direction discarded; recorded runs had no chains; tasks already support dependencies; a later step cannot see an earlier step's staged change), three options, option A recommended.
- **Acceptance passed** (2026-11-25): the user chose to design despite the recorded runs, then accepted all four decisions (option A; callee before caller, cycles kept together; dependent steps seeded with earlier staged changes; optional `after` on `TaskPlan` steps); docs checks pass.

#### T-234: `koteli-cli task approve` — answer a waiting merge from any terminal
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol, kotelid, client, CLI, application (approvals)
- **Desc**: asked for by the user 2026-11-25 ("task approve, next") after S3b. New RPC `approve_task` (`task_id`, `deny?`) → `task_id`, `approved`; `koteli-cli task approve <id> [--deny]`. It answers a gate parked by S3b; a task with no conversation now parks too (without a notice) instead of being refused, answerable only this way; 30-minute limit as before. The conversation notice names the command.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid`: a high-risk task (`src/auth/token.rs`) killed mid-attempt resumed at start and parked its gate; `koteli-cli task approve` on an unknown task printed `error: task … is not waiting for a merge approval`, exit 2; on the parked task printed `Approved the merge of task …`, exit 0, the log showed `unverified merge approved … by=the human using koteli-cli task approve`, the task `Merged`, the file changed; a second approve exited 2. Unit tests, each seen failing first: answering a parked gate with and without a conversation (and once only), the CLI's text, JSON, and exit 2. UNVERIFIED live: a task with no conversation (every daemon task comes from a chat; unit-tested).

#### T-233: I-051 S3b — a gate no turn waits on is asked in its conversation
- **Status**: ✅ done | **Priority**: medium | **Area**: application (approvals, chat turns), CLI
- **Desc**: the [plan](../.agents/plans/2026-11-25-i051-s3b-parked-gates.md): a merge gate with no registered turn parks per conversation (or is decided by policy in `automate`), the conversation gets a notice, and the next turn there asks it before its model runs; 30-minute limit; a task with no conversation is refused as before. Corrected the S2 docs, which said such a gate waits for a `task approve` command that does not exist.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid`: a high-risk task (`src/auth/session.rs`) was killed mid-attempt and resumed at start; the log showed `parked a merge approval for the conversation's next turn`, the conversation got `Task … waits for your approval to merge its change. Send any message …`; `koteli-cli chat --resume <id>` sent `any news?`, was asked `Merge a change that was not fully verified? … [y/N]`, answered `y`; the log showed `unverified merge approved … by=the human in chat session …`, the task `Merged`, and the file changed. Unit tests, each seen failing first: parked and asked by the next turn (an ignored prompt parks again), a deny refuses, no turn in time refuses, the CLI shows a notice as `·`. UNVERIFIED: the `automate` branch live (it reuses the existing policy decision), and the TUI and GUI asking it live (they show any turn's prompt).

#### T-232: I-051 S3 — suspend on provider outages
- **Status**: ✅ done | **Priority**: medium | **Area**: core (runtime), shared, application (delegation)
- **Desc**: the [plan](../.agents/plans/2026-11-25-i051-s3-suspend-on-outage.md): an attempt that fails on an unavailable provider with a checkpoint suspends the task (`Running -> Suspended`, attempt recorded `failed (provider)`); a runtime-owned timer queues it again after 60 s (`Suspended -> Queued`, new transition) and it continues from the checkpoint, for up to 30 minutes from the first suspension, then fails as before; suspended time is off the task's budget and `run_coding_task`'s wait deadline, whose progress says it is suspended. Gates after a restart (ADR-0017 Decision 3) split off to S3b.
- **Acceptance passed** (2026-11-25): live with a scratch `kotelid` and a stub that answered the worker's second call 503 until a flag existed: `task list` showed `Suspended` 47 s in; the log said `task suspended … retry_after_secs=60 left_secs=1800`, then 60 s later `trying a suspended task again` and `code worker resumes an interrupted attempt … turns=1`; after the flag, the same task id ended `Merged`, `src/c.rs` got the marker, and the `ask` output showed `suspended: the model provider is unavailable; …`. Unit tests, each seen failing first: suspend and continue (attempts `create, continue, continue`, both outages recorded `failed (provider)`), past the limit or without a checkpoint fails, cancelled while suspended stays cancelled, the transition table, the delegation not cancelling a suspended task past its deadline. UNVERIFIED live: the 30-minute limit (unit-tested with a short limit).

#### T-231: I-051 S2 — resume at start and tell the conversation
- **Status**: ✅ done | **Priority**: medium | **Area**: application (daemon), shared, TUI, GUI
- **Desc**: the [plan](../.agents/plans/2026-11-24-i051-s2-resume-at-start.md): at start the leftover agent snapshots name the tasks to resume; `TaskService::resume_at_start` retries each whose checkpoint resumes, with `resumes` set so it is never resumed on its own again, and skips split-task steps; a follower posts a `task_notice` message to the delegating conversation when each ends (held while a turn runs) and publishes `ConversationNoticeAdded`; the TUI and GUI show notices as muted lines and reload an idle conversation on the event.
- **Acceptance passed** (2026-11-24): live with a scratch `kotelid` and a stub that held the worker's second call once: SIGKILL during the hold left `agent-….json` and `checkpoints/task-….json`; the next start logged `retrying task … resume=Resume { turns: 1, files: 1 }` and `code worker resumes an interrupted attempt`, the retry `Merged`, `src/a.rs` got the marker, and the conversation record's last message was `user untrusted_data task_notice | Task … resumed after the daemon restarted and ended Merged.` (since lowercased). Second run, `src/b.rs` edited while stopped: `stays interrupted … reason=src/b.rs changed since the interruption`, the edit kept. Unit tests, each seen failing first: choosing resumes and each skip reason, the notice on an idle and a running conversation, the task record with and without `resumes`, the notice text, the GUI reload and rendering, the TUI rendering. UNVERIFIED: the TUI and GUI reloading on the event live (unit-tested on the GUI only; the TUI path reuses its stored-conversation catch-up).

#### T-230: I-051 S1 — design resume at start and runtime suspension
- **Status**: ✅ done | **Priority**: medium | **Area**: runtime (design)
- **Desc**: [ADR-0017](../docs/adr/0017-interrupted-work-resumes.md) and its [plan](../.agents/plans/2026-11-24-resume-and-suspend.md): snapshots index what to resume and checkpoints hold the state; a resumed task's outcome is a `notice` in the conversation that delegated it; a gate after a restart is a typed prompt there; provider outages suspend for up to 30 minutes; at most one automatic resume per task per start.
- **Acceptance passed** (2026-11-24): the user chose auto-resume with the outcome posted, suspension on outages, and the record's `notice` kind with a migration note; docs checks pass.

### I-050 Pre-release 0.2.0-rc.1 (stopped 2026-11-24)

#### T-228: I-050 S2 — a readable changelog and the 0.2 line as the migration release
- **Status**: ✅ done | **Priority**: medium | **Area**: changelog, protocol (test), docs
- **Desc**: the audit's decisions. `[Unreleased]` regrouped by a script into one section per kind (Added 200, Changed 70, Deprecated 2, Removed 4, Fixed 71, Security 2), every entry verbatim and newest first, under a four-item highlights list; the release runbook now says to add an entry under its kind's existing section, never a new heading. `removed_path_guidance_lasts_one_migration_release` compares the version's `major.minor` (`release_line`), so the guidance and the deprecated paths last through the 0.2 line.
- **Acceptance passed** (2026-11-24): the regroup kept all 349 entries (a second check: the 2,015 sorted entry lines before and after are identical; only the highlights are new). The test passes at `0.1.0`; scratch bumps (reverted) to `0.2.0-rc.1` and `0.3.0` fail asking for `Some("0.2")` and `Some("0.3")`; `release_line` has its own test. Docs checks and the gate pass.

#### T-227: I-050 S1 — audit the pre-release readiness list
- **Status**: ✅ done | **Priority**: medium | **Area**: release (audit only)
- **Desc**: each readiness item with its state and blocker in `.agents/plans/2026-11-24-pre-release-readiness.md`: the gate, the Windows-only checks, the version-pinned tests on an uncommitted scratch bump, the changelog's shape, the release workflow, and the docs that name the version.
- **Acceptance passed** (2026-11-24): ten items in the [audit](../.agents/plans/2026-11-24-pre-release-readiness.md); a scratch bump to `0.2.0-rc.1` (reverted, not committed) failed only `removed_path_guidance_lasts_one_migration_release`; the user chose to tag the rc with the Windows-only checks UNVERIFIED, the 0.2 line as the migration release, and a regrouped changelog with highlights; `check_agent_files.py` passes.

### I-049 GUI on screen (closed 2026-11-24)

#### T-226: I-049 S5 — one `default_agent` every client starts with
- **Status**: ✅ done | **Priority**: medium | **Area**: application (config, status), protocol, cli, tui, gui, docs
- **Desc**: checklist item G2. A `default_agent` key in the user's `koteli.toml` (default `build`, empty refused) that the daemon reports in `daemon_status` (`default_agent`, optional and additive); `koteli-cli ask` uses it when `--agent` is absent (`ask_profile`), the TUI starts blank tabs on the agent whose profile it names (`AgentType::from_profile`, a custom profile leaves the TUI's own), and the GUI starts new conversations with it unless `/agent` chose (`DefaultAgentLoaded`).
- **Acceptance passed** (2026-11-24): config, `ask_profile`, TUI, and GUI tests, the TUI and GUI ones seen failing against a break. Live with `default_agent = "planner"`: `koteli-cli --output json status` reported `planner`; `koteli-cli ask "hi"` ran on `profile "planner"` (its error named it); the TUI's `/status` showed `Agent: Plan`; the GUI's composer read `Agent: planner` (guarded capture).

#### T-225: I-049 S4 — every GUI view reachable from the keyboard
- **Status**: ✅ done | **Priority**: medium | **Area**: gui, docs
- **Desc**: checklist item G7. Window-wide keys: `Alt+Up`/`Alt+Down` open the previous or next conversation (`adjacent_conversation`, clamped; from none, the first), `Ctrl+G` the open conversation's graph or every one's (`graph_target`), `Ctrl+R` refresh, and `Alt+1`–`Alt+4` the waiting prompt's answers (`prompt_answer_action`, the same `AnswerConfirm` a button sends), each button showing its key. Departs from the queue's wording on purpose: `Alt` keys instead of Up/Down in the sidebar and Tab on the card, since the composer keeps Up/Down for its command list and Tab for completion.
- **Acceptance passed** (2026-11-24): model tests for the three helpers, seen failing against a break of the stepping. On screen (guarded captures): `Alt+Down` opened the first conversation and then the next; `Ctrl+G` opened that conversation's graph; a delegation card showed `Allow once  Alt+1` … `Deny  Alt+4`, and `Alt+1` allowed it (`Allowed once`, the task ran). UNVERIFIED on screen: `Ctrl+R` (no visible change without new data; it dispatches the existing refresh).

#### T-224: I-049 S3 — readable tasks table, Ctrl+L returns, rows say awaiting and when
- **Status**: ✅ done | **Priority**: medium | **Area**: gui, docs
- **Desc**: checklist items G3, G4, G6, G8, G9. The tasks row narrows its fixed columns and gives the description a 140 px floor; times show as `MM-DD HH:MM UTC` through a pure `short_time` (no date library in the GUI); the model records the conversation open last after every action, and `Ctrl+L` from another view goes there (`composer_target`), a new conversation only when none exists; a waiting sidebar row says `awaiting you`, others show the daemon's `updated_at`.
- **Acceptance passed** (2026-11-24): model tests for `short_time`, `composer_target` (including a conversation opened by a sent prompt, the case first seen failing on screen), and listed update times, seen failing against a break. On screen (the user's display, guarded captures of the check's window only): the sidebar showed `awaiting you` on the waiting row and times on the rest; the tasks table showed `Append a marker comm…` and `11-24 07:59 UTC`; after a fix, `Ctrl+L` from the tasks returned to the conversation just sent. A conversation made in the window shows no time until the next list reload (noted, not fixed).

#### T-223: I-049 S2 — the GUI's list stays current, a lost connection reads as a state, remotes are named
- **Status**: ✅ done | **Priority**: medium | **Area**: gui, docs
- **Desc**: checklist items G1, G5, G10, G11. The model reloads the conversation list when `ChatTurnStarted`, `ChatTurnAwaiting`, or `ChatTurnEnded` names a conversation the window is not following, and a reload keeps the list newest first (threads made here and not stored on top, then the daemon's order); the last three "thread" strings say "conversation"; `ConnectionFailed` and `EventStreamClosed` set a `disconnect_reason` in the shared wording (with the remote's advice) shown muted under `Not connected · click to retry` (clamped to four lines) instead of the red error banner; the model records the remote it connects to, and the status reads `Connected · home (<host>:<port>)`.
- **Acceptance passed** (2026-11-24): model tests for the reload rule, the list order and a cleared waiting mark, and the disconnect reason (local and remote, no banner), each seen failing against a break. On screen (scratch daemon, stub model, `koteli-gui` on the user's display, captures cropped to the check's window and refused while anything overlapped it): a conversation `koteli-cli` started appeared without a reconnect; one left waiting appeared at the top with its mark, which cleared when `koteli-cli chat --resume` answered it; stopping the daemon showed `daemon not reachable: the connection was lost; start kotelid and retry` under the status with no banner; with `--daemon home` the status read `Connected · home (127.0.0.1:47813)` and, after the daemon stopped, the remote's reason and advice. Two captures taken while one of the user's terminals covered the window showed that terminal instead; they were viewed, then deleted, and the capture helper now refuses while another window overlaps.

#### T-222: I-049 S1 — walk every GUI flow since I-045 on the display
- **Status**: ✅ done | **Priority**: medium | **Area**: gui (looking only)
- **Desc**: a scratch daemon (stub model) and `koteli-gui` on the user's Hyprland display, driven from `koteli-cli` and by keys sent to the GUI window; screenshots cropped to the window, kept out of git; a checklist with each flow's result and each defect's proposed fix in `.agents/plans/2026-11-24-gui-on-screen.md`.
- **Acceptance passed** (2026-11-24): 14 flows walked on the display, 16 screenshots cropped to the check's own window (by pid; the user's own `koteli-gui` was never captured or sent keys), kept out of git; 11 defects with proposed fixes in the [checklist](../.agents/plans/2026-11-24-gui-on-screen.md); the user picked all eleven (G2 as a `default_agent` setting); `check_agent_files.py` passes. Mouse-only flows (opening a sidebar row, a card's buttons, Refresh) were not tried: no click input here, which is G7.

### I-048 Consistency and polish (closed 2026-11-24)

#### T-221: I-048 S5 — Current docs pages checked against the code
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: audit item D2. A scan of all 25 Current pages for cited files, line numbers, Rust paths, and `koteli-cli` flags found no drift; the six oldest pages were read claim by claim against the code. Fixed: `smart-compaction.md` (compaction runs in the daemon, local only as a fallback), `self-contained.md` (`--daemon`, and the client-token, TLS-key, and remotes files), `architecture.md` (the TLS listener, the client's socket type, `--daemon`). Re-dated after checking: `scheduler.md`, `web-tools.md`, `testing-strategy.md`. Recorded in the [audit](../.agents/plans/2026-11-24-consistency-audit.md#d2-pass-i-048-s5-2026-11-24).
- **Acceptance passed** (2026-11-24): every drift found is fixed (none needed the user's pick); `check_docs.py`, `check_markdown_links.py`, and `check_agent_files.py` pass. UNVERIFIED: pages checked since 2026-11-12 were not read line by line beyond the lists `check_docs.py` holds.

#### T-220: I-048 S4 — the TUI's slash commands listed and held by `check_docs.py`
- **Status**: ✅ done | **Priority**: medium | **Area**: docs, scripts
- **Desc**: audit item D1. The interaction model's TUI section now lists every slash command `/help` shows (with arguments) and every alias with its target; `check_docs.py` gained a `TUI slash command` surface that reads the commands and `SLASH_ALIASES` from `apps/tui/src/model/chat/input.rs` and requires each in backticks under the `## TUI` heading. The TUI's chat-view text (markdown rendering, selection, find, `/undo`, the slash list, the composer), which sat under the CLI heading, moved into the TUI section unchanged, and its older aliases sentence gave way to the new list.
- **Acceptance passed** (2026-11-24): before the table, `check_docs.py` failed with 41 `does not name the TUI slash command` errors; after it, it passes. Script tests for a missing command and a missing alias (a command named only in the GUI section still fails) pass with the rest of `test_check_docs.py`; `check_markdown_links.py` and `check_agent_files.py` pass.

#### T-219: I-048 S3 — one sentence per event across clients, and the JSON shapes documented
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol (wording), cli, tui, gui, docs
- **Desc**: audit items M1, M2, J1. `koteli_protocol::wording` holds the sentences every client shows: `prompt_settled_text` (`<tool> allowed|answered|denied by <client or automation>`, or the expiry), `NOT_CONNECTED`, `daemon_advice`, and `daemon_not_reachable` (local or remote). The CLI's connection errors, the TUI's status and disconnected screen (remote-aware: it names the remote and stops advising `kotelid` for it; the status bar says `Not connected`), the TUI's offline messages, and the GUI's connect failure and disconnected texts use them; the GUI shows a prompt that expired elsewhere with the expiry sentence. The interaction model documents which `--output json` lists print one array and which NDJSON (no output change).
- **Acceptance passed** (2026-11-24): helper tests; client tests updated to the sentences; changing the helper's wording failed the protocol, CLI, TUI, and GUI tests together, so all four use it; a TUI view test for the remote disconnected screen, seen failing with the remote branch removed. Live with no daemon: `koteli-cli status` printed ``daemon not reachable: …; start `kotelid` and retry``, `--daemon home status` printed ``remote daemon `home` not reachable: 127.0.0.1:43999: …; check that remote daemon `home` runs and that its tunnel, if any, is open``; the TUI's disconnected screen (via `/tasks`) showed `Not connected to the daemon` with `$ kotelid` locally, and with `--daemon home` named the remote and its advice without `$ kotelid`. UNVERIFIED: the GUI on screen (model tests); a prompt settled elsewhere seen live (unit-tested in each client).

#### T-218: I-048 S2 — one name for conversations, `/stop`, bare list commands, shared descriptions, `ask --agent`
- **Status**: ✅ done | **Priority**: medium | **Area**: tui, gui, cli, docs
- **Desc**: audit items N1–N5. User-facing "session" and "thread" become "conversation" in the TUI and GUI (picker, notices, `/status`, graph titles and buttons, the per-conversation allow button) and in `koteli-cli` (`ask`'s stderr line and its waiting message, `task list`'s column, `audit`'s label); JSON and wire names unchanged. TUI `/conversations` (the picker; `/session` and `/sessions` became aliases) and `/stop`; the eight slash commands both clients share now have one description; bare `koteli-cli conversation` and `remote` list; `ask --agent` with `--profile` as an alias.
- **Acceptance passed** (2026-11-24): tests for `/stop` (idle notice and a stopped turn) and the parser (bare lists, `--agent` and `--profile`), each seen failing against a break; the TUI's, GUI's, and CLI's existing tests updated to the new wording and passing; a script comparing the shared slash descriptions found all eight equal. Live against a `mock` daemon: `ask --agent build "hi"` printed `conversation <id>` and the answer, `ask --profile build` still ran, bare `conversation` and `remote` listed; in a TUI pty `/conversations` and `/session` opened the `Conversations` picker (`Select Conversation`, `No saved conversations`), `/stop` while idle drew `No turn is running to stop`, `/new` drew `Started a new conversation.` UNVERIFIED: the GUI on screen (model tests).

#### T-217: I-048 S1 — audit names, messages, exit codes, and docs across clients
- **Status**: ✅ done | **Priority**: medium | **Area**: cli, tui, gui, docs (audit only)
- **Desc**: list each mismatch across `koteli-cli`, the TUI, and the GUI (names and options, messages for the same failure, exit codes) and each Current `docs/` page that no longer matches the code, with where it shows, a proposed fix, and its compatibility cost, in `.agents/plans/2026-11-24-consistency-audit.md`.
- **Acceptance passed** (2026-11-24): the [audit](../.agents/plans/2026-11-24-consistency-audit.md) lists 12 items with code references, CLI exit codes run against a scratch home (no mismatch, E1), and mechanical docs checks (D2); the user picked N1–N5, M1, M2, J1 (document), D1, D2 and dropped M3; `check_agent_files.py` passes.

### I-047 Secure remote sessions (closed 2026-11-24)

#### T-216: I-047 S6 — live: a client on another network attaches, answers, and is revoked
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: the Initiative's exit run, recorded in the interaction model's remote daemons section; no code change. No root was available, so the client ran in a rootless `unshare -rn` namespace (only `lo`) reaching the daemon only through a Unix-socket bridge, with a rootless `sshd` for the `ssh -L` path. The run found that a `[remote] listen` on one address goes stale when the machine's address changes; the configuration page now says to bind `0.0.0.0` on such machines.
- **Acceptance passed** (2026-11-24): against a real `kotelid` with the stub model and `[remote] listen = "0.0.0.0:47615"`: inside the namespace the daemon's address was `Network is unreachable`; over `tls` (pinned fingerprint, through the bridge) `conversation list` showed `awaiting you: run_coding_task` left by a local `ask --unattended wait`, and `chat --resume` allowed it; the local `ask` printed `Merged` and `src/a.rs` gained `// touched`; over a real `ssh -L` `conversation list` showed it `completed`; after `clients revoke ns-laptop2` both `--daemon tls status` and `--daemon ssh status` exited 3 with `refused the connection: invalid daemon token`. UNVERIFIED: a physically separate host; the GUI on screen.

#### T-215: I-047 S5 — clients show the token's name
- **Status**: ✅ done | **Priority**: medium | **Area**: core (chat event), application (conversion), tui, docs
- **Desc**: ADR-0016 Decision 5 in clients. The GUI (`from`) and `koteli-cli chat --resume` (`[<client>] > …`) already showed `by_client`, which the daemon fills with the token's name since S2. The TUI now names the client on a prompt settled elsewhere (`` `laptop` allowed write_file. ``), and, when following another client's turn, asks for `user_message` and says ``Message from `laptop` ``: a core `ChatEvent::UserMessage { messages, by }` mirrors the wire event, the relay forwards it only for observed turns, and it never settles an open prompt.
- **Acceptance passed** (2026-11-24): TUI tests (a token-named and a `client-<n>` prompt settled elsewhere; a followed turn's sender noticed without closing an open prompt), each seen failing against breaks of the wording, the notice, and the settle rule. Live against a real `kotelid` (mock provider) with a laptop remote holding a client token: a local TUI in a pty had its conversation open, the laptop sent `second from the laptop` with `koteli-cli --daemon home chat --resume <id>`, and the TUI drew the message and ``Message from `laptop` ``; a local `koteli-cli chat --resume` following the same conversation printed `[laptop] > third from the laptop`. UNVERIFIED live: a prompt answered by the laptop (needs a tool-calling stub model; unit-tested); the GUI on screen (model tests).

#### T-214: I-047 S4 — the TLS listener
- **Status**: ✅ done | **Priority**: medium | **Area**: application (config), kotelid, protocol, client, cli, docs
- **Desc**: ADR-0016 Decision 4. `[remote] listen` / `max_clients` (user's `koteli.toml` only; validated); `kotelid::remote_tls` creates and keeps a self-signed certificate in `~/.koteli/auth/remote-key.pem` (rcgen, 0600) and serves TLS 1.3 only (rustls on ring); the connection loop is generic over plain or TLS streams, and the handshake shares the 10 s authentication deadline and its own waiting set (`listener="remote"`). The remote listener takes client tokens only, at most `max_clients` distinct tokens (amended by the user from connections after the live run: one `ask` opens two). `client_token.issue` returns the listener and fingerprint (`remote?`, additive); `pair` prints the `remote add … --fingerprint` line. Client: `koteli_client::transport::Transport` (plain or TLS) with a verifier that accepts only the pinned fingerprint; remotes store an optional `fingerprint` (additive; a remote with one may be any address). New dependencies (approved in S1): `rustls`, `tokio-rustls`, `rcgen`, all on `ring`.
- **Acceptance passed** (2026-11-24): an end-to-end test of the real client against the TLS listener (pinned client served; same token's second connection fits a cap of 1; a second token, another certificate, and the per-start token refused; plain TCP gets no answer), seen failing against breaks of pinning, the cap, the token policy, and per-token sharing; config, identity, and store tests. Live with a scratch home, the client reaching the daemon at this machine's Wi-Fi address (no second host; `ip netns` needs root): without `[remote]` `ss` showed only `127.0.0.1:47413/47414`; with it also `10.202.26.141:47415` and `remote-key.pem` mode 600; `pair` printed the fingerprint and the `remote add` line; `remote add away 10.202.26.141:47415 --fingerprint … --token -` stored it and `--daemon away status` and `ask --yes "hi"` (`[mock response to: hi]`) answered over TLS under `max_clients = 1`; a second token was refused naming `max_clients`; a wrong fingerprint was refused naming both; the certificate was the same after a restart. UNVERIFIED: a client on a second host or network namespace (S6); the GUI on screen.

#### T-213: I-047 S3 — clients name a remote daemon
- **Status**: ✅ done | **Priority**: medium | **Area**: shared, client, cli, tui, gui, docs
- **Desc**: ADR-0016 Decision 3. `koteli_client::remotes` keeps `~/.koteli/remotes.json` (0600 at creation, `schema_version: 1`, a newer schema refused and never rewritten) and accepts only loopback addresses until the TLS listener exists; `DaemonClient::connect_remote`. `koteli-cli remote add|list|remove` (`--token -` reads stdin) and a global `--daemon <name>` / `KOTELI_DAEMON`; `koteli --daemon` and `koteli-gui --daemon` connect and reconnect to it. Against a remote, turns name a project-relative root: `ask`/`chat --resume` send `--root` as given (default `.`, absolute refused), the TUI sends `.`, plain `chat` is refused; refused tokens and closed tunnels have messages that say what to fix. The certificate fingerprint is left to S4.
- **Acceptance passed** (2026-11-24): store tests (endpoint with token, loopback-only, validation, 0600, newer schema untouched) and root tests (CLI and TUI, seen failing with the remote rule removed). Live against a real `kotelid` through a TCP forward on 43137 standing in for `ssh -L`, the client with its own empty home in a folder with no project: `remote add home 192.168.1.5:42137` refused (exit 2); `remote add home 127.0.0.1:43137 --token -` stored it (mode 600); `--daemon home status` and `KOTELI_DAEMON=home conversation list` answered; a remote with a wrong token: `refused its client token … koteli-cli pair` (exit 3); an unknown name: exit 2; `--daemon home ask --yes "say hi"` answered `[mock response to: say hi]` and the conversation showed on the daemon's machine (before the fix it failed `turn root … is outside the project`); `--daemon home chat` refused, `ask --root /tmp` refused (exit 2); the TUI in a pty with `--daemon home` sent a message that the daemon stored as a new conversation, root accepted; after `clients revoke laptop` the next command was refused, and with the forward closed: `unreachable … Is its tunnel (ssh -L) open`. UNVERIFIED: `koteli-gui --daemon` on screen (built, tests pass); a real `ssh -L` (a TCP forward stood in).

#### T-212: I-047 S2 — client tokens
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol, kotelid, client, cli, docs
- **Desc**: ADR-0016 Decision 1. `kotelid::client_tokens` keeps `~/.koteli/auth/clients.json` (0600, `schema_version: 1`, `blake3` hashes only); `authenticate` accepts the per-start token or a client token; a client-token connection takes the token's name as its `by_client`, cannot call `client_token.*`, and closes when its token is revoked (at once on that daemon) or expires or is revoked elsewhere (checked every 2 s), also mid-request. New RPCs `client_token.issue|list|revoke`, `DaemonClient` methods, and `koteli-cli pair` and `koteli-cli clients [list|revoke]`.
- **Acceptance passed** (2026-11-24): store and connection tests seen failing against deliberate breaks (no close on revoke or expiry, client tokens allowed to manage tokens, the secret not checked); a protocol fixture pins the messages. Live against a real `kotelid` with a scratch home: `pair --name laptop` printed a `kt1_…` token (exit 0), a second `laptop` was refused (exit 5); a raw TCP client authenticated with it and `daemon_status` answered, `client_token.list` was `permission_denied`; `clients` listed `laptop` with `last used`; `clients.json` was mode 600 without the secret; a connection held open closed 2.1 s after `clients revoke laptop` was run at 2 s, and the token was then `invalid daemon token`; a `--expires 5s` token was refused with `client token expired` after 8 s; a token paired before a daemon restart authenticated after it; the per-start token's `status` kept working. UNVERIFIED live: a revoke closing a connection mid-stream (covered by the code path racing every request, not observed with a running turn, since no client can send a client token until S3).

#### T-211: I-047 S1 — design remote sessions
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: the [remote sessions design](../docs/core/security-model.md#remote-sessions-design): evidence from the listeners, the handshake, the token file, client discovery, and labels; a threat model; options (in-daemon TLS, SSH tunnel, both in order); the recommended build slices with observable acceptance; the persisted, wire, and dependency decisions for the user. A Design row in `gaps.md`.
- **Acceptance passed** (2026-11-24): the user accepted option C (tokens, remote endpoint, TLS listener, labels, live), `rcgen` for the key, the persisted files and public surface as designed, and loopback unchanged; recorded in the design's Decisions and [ADR-0016](../docs/adr/0016-remote-daemon-clients.md). `check_docs.py` and the link check pass.

### I-046 Finish ADR-0015 in every client (closed 2026-11-24)

#### T-210: I-046 S5 — live: a TUI answers a conversation `koteli-cli` left waiting
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: the Initiative's exit run, recorded in the conversational agent page; no code change.
- **Acceptance passed** (2026-11-24): against a real `kotelid` with the stub model and a fresh scratch home, the TUI in a pty: `koteli-cli ask --unattended wait "TARGETS: src/a.rs"` left `run_coding_task` for another client and `conversation list` showed `awaiting you: run_coding_task, unattended: wait`; a fresh TUI's `/sessions` listed the row with `daemon` and `awaiting you: run_coding_task`, opened it from the daemon (`Opening the conversation from the daemon…`, `Loaded session`), and allowed the delegation; the worker's question left `ask` waiting (`ask_human waits for an answer from another client`, list `awaiting you: ask_human`), the TUI showed `A worker asks` with the question and an answer box, and the typed answer reached the worker (`The human answered: append the word koteli`); the task merged and `ask` reported `Merged`; the list then read `4 messages, completed`. Gate passes.

#### T-209: I-046 S4 — automated merge-gate and worker-question answers published as `PromptResolved`
- **Status**: ✅ done | **Priority**: medium | **Area**: application, docs
- **Desc**: in `automate`, `ChatApprovals` now announces what it decided on the turn's stream: the merge gate as `allow_once` or `deny` (`automate_merge`), a worker's question as `ask_agent` with the fixed reply, both `by: automation`, through the delegation's `ProgressSink` (bounded wait, never holding the merge or the worker). No prompt is shown, as before.
- **Acceptance passed** (2026-11-24): the automate test now asserts the two announcements (names, ids, answers, `automation`) for both `automate_merge` values and that nobody is asked; it failed with the announcement removed. Live against a real `kotelid` and the stub: `koteli-cli ask --unattended automate "TARGETS: src/auth/session.rs"` ran, the gate refused (the default `refuse`), and a client attaching late to the finished turn with `prompt_resolved` replayed `run_coding_task` `allow_once`, `ask_human` `ask_agent` (the reply the worker logged), and `merge_unverified` `deny`, all `by_client: "automation"`. Docs, `CHANGELOG.md`; gate passes.

#### T-208: I-046 S3 — the TUI asks a worker's question as a question and quits while a prompt is open
- **Status**: ✅ done | **Priority**: medium | **Area**: tui, docs
- **Desc**: a worker's question (`ask_human`) opens as `A worker asks` with an answer box instead of the tool buttons; Enter sends the typed answer, Enter alone or Esc declines. `Ctrl+Q` quits while any prompt is open, leaving it unanswered in the daemon (its answer channel drops, which sends nothing).
- **Acceptance passed** (2026-11-24): tests seen failing against deliberate breaks (a question opening on the buttons, the view drawing the tool pane, Esc going back instead of declining, a blank Enter sending an empty answer, `Ctrl+Q` not quitting): the question opening in its answer box, the answer sent or declined, a tool's ask box still going back on Esc, `Ctrl+Q` quitting from a tool prompt and a question without answering (a plain `q` typed), the question pane's lines. Live in a pty against a real `kotelid` and the stub: a TUI delegation's question opened as `A worker asks` / `Which marker text should I append?` / `Answer: Type your answer`, the typed answer reached the worker (`The human answered: use the word koteli`) and the task merged; a second run pressed `Ctrl+Q` with the question open, the TUI exited 0 with `A turn keeps running in kotelid`, and `conversation list` still showed it `awaiting you: ask_human`. Docs, `CHANGELOG.md`; gate passes.

#### T-207: I-046 S2 — unattended mode shown and switched in every client
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol, application, tui, gui, cli, docs
- **Desc**: `/unattended [wait|automate]` in the TUI and the GUI shows the conversation's mode or sets it, sent once with the next turn; `koteli-cli ask --unattended wait|automate` sets it for its turn (`wait` leaves a prompt it would deny for another client); `conversation list` shows a chosen mode. `chat_agent.start` gained an optional `unattended` so a client's first, importing turn can set it (additive; an older daemon ignores it).
- **Acceptance passed** (2026-11-24): tests seen failing against deliberate breaks (an import ignoring its mode, `ask` not sending it or denying in `wait`, the TUI never sending, mapping, or learning it, the GUI never sending it or a list overwriting an unsent choice, the list not showing it): the protocol field, the daemon storing an import's mode and running an unstorable import in it, `ask --unattended` parsing and both modes, the TUI sending a choice once on a send and an import and taking the daemon's, the GUI's command on a stored and a new thread. Live against a real `kotelid` and the stub model: `ask --unattended automate` without `--yes` ran a delegation to `Merged`, the worker's question answered "no human is available", the record `unattended: automate`; `ask --unattended wait` printed `run_coding_task waits for an answer from another client` and `conversation list` showed it `awaiting you: run_coding_task`; a TUI in a pty showed `the daemon's default`, then `automate from the next turn`, then `automate`, and through a logging proxy its first turn (`chat_agent.start`) set `automate` and its second (`conversation.send`) set `wait`, as the record kept. The GUI on screen UNVERIFIED (reducer tests). Docs, `CHANGELOG.md`; gate passes.

#### T-206: I-046 S1 — the TUI lists the daemon's conversations
- **Status**: ✅ done | **Priority**: medium | **Area**: tui, docs
- **Desc**: the session picker lists the daemon's conversations (`conversation.list`) beside local sessions, marking `awaiting you` while a prompt waits, those another client started included; opening one the TUI never had loads it from the daemon into a new local session under the same id and follows a running turn.
- **Acceptance passed** (2026-11-24): tests seen failing against deliberate breaks (the merge dropping the daemon's conversations, opening never reading from the daemon, no `awaiting` mark, the picker never refreshing): the merge (a shared conversation once, a non-UUID id left out, `awaiting` by id), the picker asking the daemon when it opens, opening a daemon-only conversation into a local session under its id with its messages, the row's `awaiting you` mark. Live in a pty against a real `kotelid`: `koteli-cli ask --interactive` delegated `src/a.rs` and its terminal closed while the worker's question waited (`awaiting=ask_human`); a fresh TUI's `/sessions` listed `01a209ac TARGETS: src/a.rs 0 msg daemon … awaiting you: ask_human`, Enter showed `Opening the conversation from the daemon…` and `Loaded session`, the TUI followed the running turn and showed the question, and the task merged once it was answered (the keys meant for `Ask agent` answered with an approval instead; S3 makes a question text-first). Docs, `CHANGELOG.md`; gate passes.

### I-045 Daemon-owned sessions every client can share

#### T-205: I-045 S6 — two clients on one conversation, live
- **Status**: ✅ done | **Priority**: medium | **Area**: application, docs
- **Desc**: the live run of ADR-0015 with a scripted worker that asks a question (a copy of the live-check-delegation stub whose worker calls `ask_human`, held 20 s so the TUI quits mid-turn). It found two faults, fixed here: a mid-turn attachment replayed prompts already settled (the CLI re-asked an allowed delegation and the next typed line went to it), and `awaiting` kept naming an answered delegation prompt while the delegation ran.
- **Acceptance passed** (2026-11-24): tests seen failing before each fix (a settled prompt replayed as an empty delta for old and typed attachments while an open one still arrives; an answered prompt clears `awaiting`). Live, recorded in the conversational agent page: the TUI delegated `src/a.rs`, quit mid-turn (`A turn keeps running in kotelid`); the worker's question waited with nobody attached (`awaiting=ask_human`); `koteli-cli chat --resume` answered it in text (`use the S6 marker`), the worker wrote it, the task merged, and the conversation completed. Docs, `CHANGELOG.md`; gate passes.

#### T-204: I-045 S5 — one typed prompt, answered in text
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol, application, cli, gui, docs
- **Desc**: `ChatAgentEvent::Prompt` (`kind`: tool permission, merge gate, worker question; `title`, `details`, the `answers` that apply, `accepts_text`), derived on the way out from the one stored `ConfirmRequest` for attachments that name `prompt`, so one prompt keeps one cursor; `koteli-cli ask --interactive` and `chat --resume` answer it on the terminal (a worker's question in text); the GUI's cards offer the listed answers and the composer answers an open question. The TUI answers prompts as before (ADR-0015 Decision 8).
- **Acceptance passed** (2026-11-24): tests seen failing against deliberate breaks (no typed shaping, kinds mixed up, a question always declined, `--interactive` ignored, the composer never answering, typed prompts dropped in the GUI): the kind table, one prompt in both shapes at one cursor, the typed-line table, `ask --interactive` answering a question in text, a tool with y, and an older daemon's `ConfirmRequest`, the GUI's card answers and composer answer, the parse checks, the protocol fixture. Live in a pty against a real `kotelid`: `ask --interactive` showed `Allow write_file?` with its hint; a text answer reached the agent (`user asked agent: use a different path please`) and wrote no file; `y` wrote `notes-y.txt`. A worker's question answered live is S6's; the GUI on screen is UNVERIFIED (S4d). Docs, `CHANGELOG.md`; gate passes.

#### T-203: I-045 S4d — the GUI opens the daemon's conversations
- **Status**: ✅ done | **Priority**: medium | **Area**: gui, docs
- **Desc**: on connecting (and on refresh) the GUI lists the daemon's conversations as threads that load when opened (`conversation.get`: text, tool calls as settled cards; a running turn followed), marked approval-needed while a prompt awaits; a thread the daemon keeps sends with `conversation.send`, a new thread's first turn imports and later turns send; the follower asks for `user_message` and `prompt_resolved`; a `ChatTurnStarted` on the event stream for an idle open thread is followed, another client's prompt shown with its label, and an approval card settled elsewhere closes with who answered.
- **Acceptance passed in part** (2026-11-23): reducer tests seen failing against deliberate breaks (no events asked, never sending, no following, another client's message dropped, resolutions ignored, opening without loading): listing and opening a conversation, sending only what is new, import-then-send on a daemon that keeps conversations and import-only on an older one, following another client's turn once, the own turn's message not repeated, the settled-card table, a conversation opened mid-turn following it, the bubble label; the fake daemon refuses an attach that does not ask for the shared events. **UNVERIFIED on screen**: GPUI could not create a window on Xvfb (`PlatformNotSupported`), and the user's own display was not used without asking. The gateway calls reuse client methods `koteli-cli` exercised live in S4c. Docs, `CHANGELOG.md`; gate passes.

#### T-202: I-045 S4c — `koteli-cli` resumes a shared conversation
- **Status**: ✅ done | **Priority**: medium | **Area**: cli, client, docs
- **Desc**: `koteli-cli chat --resume <id>` runs the REPL against the running daemon's stored conversation: shows its title and last six messages, sends each turn with `conversation.send`, attaches asking for `user_message` and `prompt_resolved`, and while idle shows a turn another client sends (running or just finished) and prompts settled elsewhere; `koteli-cli conversation list` (text, or JSON one per line). Stdin is read by a detached thread so `/exit` never waits on a blocked read. `chat` without `--resume` is unchanged.
- **Acceptance passed** (2026-11-23): tests seen failing against deliberate breaks (no following, no events asked, no shared-event lines, `awaiting` ignored in the list, provider options accepted with `--resume`): the resumed turn sends only its message, another client's turn followed while idle (also one that finished between checks, a case found live and seen failing before the fix), an unknown id exits 2, the shared-event line table, the list's text and JSON, the parse checks and the help snapshot. Live in a pty against a real `kotelid` through a logging proxy: `conversation list` printed the conversation; `chat --resume` showed `Resumed "shared chat" · 2 messages` and its history, sent `conversation.send messages=1`, showed `[client-19] > from the other client` and its answer while idle, printed `your answer arrived after the prompt was settled; it was not used` and `· write_file allowed by client-13` when the second client answered first, and exited at once on `/exit`. Docs, `CHANGELOG.md`; gate passes.

#### T-201: I-045 S4b — several clients see one conversation's stream
- **Status**: ✅ done | **Priority**: medium | **Area**: kotelid, application, protocol, core, client, tui, docs
- **Desc**: `ChatAgentEvent::UserMessage` (a turn's messages and the sending connection's label, `client-<n>`) opens every agent turn; `PromptResolved` (answer, or none when it expired; who, or `automation`) is published when a tool prompt is answered, expires, or is automated, the first answer winning; `chat_session.attach` takes an optional `events` list and sends an empty delta in place of an event an attachment did not name. The TUI asks for `prompt_resolved`, closes a prompt settled elsewhere with a notice, and follows another client's turn. Automated gate and worker-question answers publish nothing yet (S5).
- **Acceptance passed** (2026-11-23): tests seen failing against deliberate breaks (no filtering, no `UserMessage`, no `PromptResolved` on an answer, on expiry, or from automation, the TUI ignoring resolutions): the session filter (both cursor sequences unbroken), the stream naming who asked and who answered (one resolution, the first answer winning), expiry and automation published, the TUI's settle table, and protocol fixtures for both events and the attach list. Live in a pty through a logging proxy against a real `kotelid`: the TUI (Build) showed a `write_file` prompt, a second client answered it over TCP (`delivered: true`), the TUI said `Another client allowed write_file.` and the file was written; the second client then sent a turn, the TUI resolved and attached to it and showed `ok: from the other client`, and the TUI's next turn went as `conversation.get` + `conversation.send messages=1`; the stored conversation held all three turns in order. Docs, `CHANGELOG.md`; gate passes.

#### T-200: I-045 S4a — the daemon owns the conversation's history
- **Status**: ✅ done | **Priority**: medium | **Area**: kotelid, application, protocol, tui, client, docs
- **Desc**: `conversation.compact` (new RPC, approved 2026-11-23) cuts a stored conversation between whole turns and replaces the older ones with one summary (the `compactor` profile, else the local structured summary); the record keeps each recent turn's start (`turns`, additive in v1) so `chat_agent.undo` takes the turn out of it (`conversation_trimmed_to`); the TUI sends with `conversation.send` when the daemon's copy has the tab's length and last message, imports otherwise, and compacts through the daemon, locally only when the daemon cannot. The compaction helpers moved from the TUI to `koteli-application`.
- **Acceptance passed** (2026-11-23): tests seen failing against deliberate breaks (offsets not moved on compaction, undo never finding a turn, the compacted record not written, the send check always failing, the TUI never asking the daemon): the store's undo and compaction tables, compaction through `ChatService` on the offline model, the wire route (`Conflict` on a stale count), the TUI's turn-start table (send on a matching copy; import on a longer, missing, or older daemon's copy, and for a retry), the TUI applying the daemon's compaction to its tab and local session; a characterization test pinned the compactor's request before the move. In a pty with a logging proxy between the TUI and a real `kotelid`: turn one `chat_agent.start`, turns two and three `conversation.get` + `conversation.send messages=1`, `/compact` `conversation.compact`, `/undo` `chat_agent.undo` and the next turn still `conversation.send messages=1`; with a `compactor` profile the stored record began with a `compacted_history` message and the turn after it went as `conversation.send`. Without one the daemon answered `compaction did not shrink the removed context`, as the TUI's local path did before. Docs, `CHANGELOG.md`; gate passes.

#### T-199: I-045 S3b — unattended mode
- **Status**: ✅ done | **Priority**: medium | **Area**: kotelid, application, protocol, docs
- **Desc**: build ADR-0015 Decision 4: `[conversations] unattended`, `unattended_wait`, `automate_merge`; a parked prompt waits `unattended_wait` while no client is attached and 300 s from an attachment; in `automate` a tool confirmation is allowed, the merge gate follows `automate_merge`, and a worker's question gets the fixed reply, each recorded as `policy`; `conversation.list` reports `awaiting`. `PromptResolved` waits for S5.
- **Acceptance passed** (2026-11-23): tests seen failing against deliberate breaks (expiry ignoring attachment, automation off in the turn loop and in the approvals, `awaiting` never filled, the config ignored): paused-time expiry table (still waiting at 301 s with no client, 300 s after an attach, back to the long wait when the client leaves), the settings table, automate in the turn loop (allowed by `policy`, no `ConfirmRequest` replayed), the gate and question table (merge / refuse / the reply, recorded `policy`; `wait` still asks), the attachment count, `awaiting` in the list and the fixture. Live against a scratch `kotelid` with `unattended_wait = 30` and a stub that calls `write_file`: in `wait` with no client the list showed `running awaiting=write_file` at 22 s and `completed awaiting=None` at 34 s, no file written, the journal `denied … by: unanswered`; in `automate` the turn completed in 3 s, `notes-b.txt` was written, the journal `allowed … by: policy`. The automated merge gate and worker question are UNVERIFIED live (unit tests only). Docs, `CHANGELOG.md`; gate passes.

#### T-198: I-045 S3a — a TUI that quits leaves its turn running
- **Status**: ✅ done | **Priority**: medium | **Area**: tui, client, docs
- **Desc**: build ADR-0015 Decision 3 for the TUI: quitting detaches instead of cancelling a turn this TUI started, and says once that it keeps running and how to stop it; a reopened tab that finds no live turn reads the daemon's stored conversation (`conversation.get`) once, appends what extends its local copy, and stages a replayable cancelled or interrupted turn as `/retry`; the migration guide for quitting no longer stopping a turn.
- **Acceptance passed** (2026-11-20): tests seen failing against deliberate breaks (quit never detaching, the write-ahead retry kept, adoption never appending, interrupted turns never offered): the quit table (daemon turn left running and named, in-process and observed turns interrupted), the reconcile table, adoption into the tab and the local session, the paged stored read. In a pty against a real `kotelid` and a stub model whose `SLOW` turns take 20 s: `/exit` mid-turn printed `A turn keeps running in kotelid: "SLOW case A". Reopen koteli to follow it; press Esc twice there to stop it.` and exited with status 0; the daemon finished the turn (`completed 2`); a new TUI showed `ok: SLOW case A` with no false `/retry`; after a daemon restart a reopened TUI printed `Caught up with a turn that ran in the daemon after this TUI quit` and the answer, and the local session held both messages; a turn the daemon was stopped in was `interrupted` with `retry_available` and reopened with `/retry`; `Esc` twice stored `cancelled`. Migration guide, docs, `CHANGELOG.md`; gate passes.

#### T-197: I-045 S2 — the daemon keeps each conversation
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol, application (daemon chat), kotelid, docs
- **Desc**: build [ADR-0015](../docs/adr/0015-daemon-owned-conversations.md) Decisions 1 and 2, and the restart part of 3: a per-project conversation store (`conversations/<id>.json`, `schema_version: 1`, atomic rewrites); `conversation.send` with only the new messages (or a retry); `conversation.list`, `get` (paged), `create`, `rename`, `delete`; `chat_agent.start` with `history` as an import; a turn running at a daemon stop stored `interrupted` with its retry; the unattended mode field stored (its behavior is S3).
- **Acceptance passed** (2026-11-20): store, service, and wire tests, each seen failing against a deliberately broken implementation (no restart recovery, no version check, no turn-end write, no cancel settle, import ignored, routes removed); fixtures pin `chat_agent.start` with `history`, `conversation.send`, a list result, and the v1 record. Seen on a real `kotelid` with a stub model: two sends carried one message each and the model received the whole history; a turn stopped by SIGTERM was `interrupted` with `retry_available` after the restart and its retry completed; an old-client import stored the client's history; `chat_session.cancel` stored `cancelled`. No `[conversations]` keys yet (S3). Docs, `CHANGELOG.md`; gate passes.

#### T-196: I-045 S1 — ADR for daemon-owned sessions shared by every client
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (ADR, conversational agent, architecture, security model)
- **Desc**: an ADR superseding ADR-0005's client-held transcript: the daemon's session store (contents, location, schema version, eviction), the session lifecycle (start, detach, re-attach, cancel, end), several attached clients (who sends the next message, a prompt answered once and shown resolved elsewhere), one typed prompt event (kind, allowed answers, text), compatibility with older clients and daemons and the migration plan, what a remote session would add (listener, TLS, token scope) without building it; evidence with code citations, options, constraints, unknowns, and S2's acceptance.
- **Acceptance passed** (2026-11-20): [ADR-0015](../docs/adr/0015-daemon-owned-conversations.md) (#386, and the unattended-mode revision carried after it) holds the user's intent, the evidence with code citations (`ChatAgentStartParams`, `CHAT_SESSION_TTL`, the 4,096-delta replay, `QUIT_CANCEL_GRACE`, `CONFIRMATION_TIMEOUT`, each client's store, an unknown event failing an older client's frame), nine decisions, compatibility and migration, alternatives, unknowns, and S2 to S6. The user added unattended mode ("when client not connected, wait for long time … additional option for automation or observing work") and accepted it ("accept change"). `check_docs.py` and the link check pass.


### I-044 Transitive impact analysis (closed 2026-11-20)

#### T-195: I-044 S3 — live check of a two-hop impact notice
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (consistency model), live check
- **Desc**: through the live delegation check, a delegated task that read only `src/c.rs` is told about a concurrent commit to `src/a.rs` through `src/b.rs`; record the notice, the daemon log line, the worker's message, and the `task status` line in the consistency model page.
- **Acceptance passed** (2026-11-20): the [live check](../docs/core/consistency-model.md#live-check-2026-11-20) records R's stream line ("may affect src/c.rs (uses src/b.rs at line 2, which uses src/a.rs)"), the daemon's `a commit made the task's reads stale … dependents=["src/c.rs"]`, the weaker notice the worker received, and `task status` `affected: src/c.rs:2 uses src/b.rs → src/a.rs` with JSON `"via": "src/b.rs"`; both tasks merged; scratch daemon and stub stopped; `~/.koteli/daemon.json` untouched.

#### T-194: I-044 S2 — tell a running task about a change two hops from a file it read
- **Status**: ✅ done | **Priority**: medium | **Area**: shared, semantic/application (code graph), core (runtime), agents (notice), protocol, clients' attempt lines
- **Desc**: build the accepted [recommendation C](../docs/core/consistency-model.md#recommendation-c-with-a-cap): a depth-2 dependents walk in two index scans per commit; a second-hop edge only for a worker that read the far file unchanged, not the changed file at its committed version, and not the middle file; at most 5 second-hop edges per notice, worded as weaker; `ReadDependency.via: Option<String>` (serde default, skipped when `None`); `task status` shows `c.rs:7 uses b.rs → a.rs`.
- **Acceptance passed** (2026-11-20): seen failing first, then passing: `a_chain_edge_names_its_middle_file_and_a_direct_one_reads_as_before` (shared: an edge without `via` decodes, `None` is not written, the wording), `dependent_lines_are_the_pairs_of_one_pass_with_each_first_line` (semantic), `a_file_two_hops_away_is_a_dependent_through_its_middle_file_and_no_further` (a real code graph over a ← b ← c ← d: c through b, no d, a file naming a and b only directly), `a_chain_reaches_a_worker_only_past_a_middle_file_it_did_not_read` (runtime filter: past a read middle file, a file told directly, and the sixth chain are dropped), `a_chain_is_told_apart_as_a_weaker_may_also` (the notice), the daemon's wire conversion keeping `via`, the protocol attempt line and the CLI event line (`c.rs:7 uses b.rs → a.rs`); `a_commit_tells_a_running_task_about_a_chain_and_its_attempt_keeps_the_middle_file` (a real runtime: the told worker, the `TaskStale` event, and the attempt record carry `via`) failed against a build that dropped `via` in `affected_reads`. Two scans per commit: `file_dependents` for five changed files of this repository took 238 to 249 ms in a debug build (119 direct edges, 244 chains), against about 108 ms per scan measured in S1. Docs (consistency model, world state), the Impact Analysis row, and `CHANGELOG.md`.

#### T-193: I-044 S1 — design telling a running task about a change that reaches its reads through other files
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (consistency model)
- **Desc**: in the [consistency model](../docs/core/consistency-model.md) page, design transitive impact: evidence with code citations (where `file_dependents` is asked and the notice built, how the module graph walks), the fan-out of real changes in this repository at 1, 2, and n hops, measured with the code graph, options with their bounds, the notice's wording for a chain, its cost while the runtime handles a commit, any wire or persisted change, constraints, unknowns, and a recommended S2 with observable acceptance.
- **Acceptance passed** (2026-11-20): the [transitive impact design](../docs/core/consistency-model.md#transitive-impact-design) section (#382) holds the evidence with code citations, the fan-out measured on this repository (closure median 68, p90 143, max 272 of 444 files; 27% of one-hop and 11% of second-hop files changed in the same commit; 4% of follow-on edits only at two hops; one index scan 108 ms in a debug build), options A to E, recommendation C, constraints, unknowns, and S2 and S3. The user accepted it ("accept"), with `via` as a persisted and wire addition. `check_docs.py` and the link check pass.

### `Ctrl+R` shows its matches (the user's order after I-043; plan agreed 2026-11-20)

#### T-190: `Ctrl+R` history search shows its matches, as Claude Code does
- **Status**: ✅ done | **Priority**: medium | **Area**: tui
- **Desc**: while searching, a list above the composer shows the matching sent messages, newest nearest it, the chosen one highlighted and the query marked in each; `↑`/`Ctrl+R` step older and `↓` newer; an empty query lists every sent message with the draft kept (before, it matched nothing); long or multi-line messages fit one row (`⏎`, `…`); `no match` when none.
- **Acceptance passed** (2026-11-20): `the_search_lists_its_matches_newest_first_and_steps_both_ways` (model), `arrows_move_through_the_search_matches_while_it_is_open` (reducer, through `on_key`), and `the_history_search_lists_its_matches_above_the_composer_newest_last` (view, from the buffer `draw` returns) were each seen failing first (stubs; the arrow bindings removed). Live: the real `koteli` in a pty (pyte-rendered) against a scratch `kotelid` on `mock`: after sending `cargo test`, `git status`, `cargo build`, `Ctrl+R` listed all three newest last with the draft kept; `cargo` left the two matches with the composer showing `cargo build`; `↑` showed `cargo test` and moved the highlight (bg `21262d`, the query alone bold); `↓` went back; `Esc` restored the draft and closed the list; the daemon stopped and `~/.koteli/daemon.json` was not written. Docs and `CHANGELOG.md`.

### The thinking levels checked against real providers (the user's order after I-043, approved with its spend 2026-11-20)

#### T-191: check the thinking levels against real providers
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure, live check
- **Desc**: `crates/infrastructure/tests/reasoning_live.rs` adds one `#[ignore]` test per adapter (OpenAI-compatible, Anthropic, Gemini). Each sends one request at `low`, capped at 1,024 output tokens, on a `~/.koteli` profile (`KOTELI_LIVE_<FAMILY>_PROFILE`, else the first on that adapter), and refuses at once without a profile or key, never printing it.
- **Acceptance passed** (2026-11-20): the user approved the spend. Kilo gateway `nvidia/nemotron-3.5-super-vl:free` and `cohere/north-mini-code:free` accepted `reasoning_effort: low` and answered with reasoning; Mistral `ministral-3b-2512` answered `400 reasoning_effort is not enabled for this model` (the field known, the model not a reasoning one, which a profile must not declare `reasoning` for; no shape fix). Anthropic and Gemini refused at once: no profile for them (UNVERIFIED). Recorded in the [conversational agent](../docs/agents/conversational-agent.md#choosing-the-model-and-thinking-level) page. Test-only; no `CHANGELOG.md` entry.

### `orchestration_benchmark` no longer misses a stop another test logged first (the user's order after I-043, 2026-11-20)

#### T-192: find why `orchestration_benchmark` sometimes fails its signals
- **Status**: ✅ done | **Priority**: medium | **Area**: application (tests)
- **Desc**: `koteli-application`'s `orchestration_benchmark` failed in the gate on the "high-risk, defect on every attempt" scenario's `no_progress_stops` signal (T-185, and again in #373's gate) and passed on rerun.
- **Cause**: `SignalCounter` is a thread-local default subscriber. tracing-core 0.1.36 caches a log line's interest process wide the first time any thread reaches it, and while at most one dispatcher is registered it asks only that thread's own default. Four other tests of the same binary reach the runtime's "retries stopped: no progress" line on their own threads (seen with a temporary probe, reverted); when one got there first while the benchmark's counter was the only dispatcher, "never" was cached and the benchmark counted 0. The scenario's other numbers (1 retry, 2 reviews) passed, so the stop itself happened.
- **Acceptance passed** (2026-11-20): `the_signal_counter_counts_a_line_another_thread_reached_first` failed run alone before the fix (`left: 0, right: 1`) and passes after; `count_signals` now keeps a second dispatcher registered while counting, so the interest is built from every registered dispatcher. The original flake did not reproduce in 340 runs before the fix (300 solo, 40 of the whole binary); after it, 200 solo and 20 whole-binary runs passed. Test-only; no `CHANGELOG.md` entry.

### I-043 Per-chat model and thinking level (closed 2026-11-20)

#### T-189: I-043 S3 — `/models` picker in the TUI
- **Status**: ✅ done | **Priority**: medium | **Area**: tui, docs
- **Desc**: `/models` opens a pane where `↑`/`↓` pick the model and `←`/`→` the level; Enter applies to the focused chat, Esc cancels; the status bar and turn footer show `model · effort`; the choice is saved in the session index; `/effort` and `/variants` open the pane; hidden on a daemon without overrides.
- **Acceptance passed** (2026-11-19): model tests (rows only from an override-capable daemon, arrows stepping only declared levels and clamping, opening on the current choice, restoring a saved choice only while its profile is declared, the label), `models_opens_the_pane_and_enter_applies_and_records_the_choice` (`/models`, `/effort`, `/variants` open it; ↓ → l Enter sets `powerful · high`, notifies, writes the session index; back to the agent's row clears it), `an_older_daemon_gets_a_notice_instead_of_the_pane`, `a_turn_carries_the_chats_model_choice_across_an_agent_switch`, `the_chosen_model_and_level_travel_as_start_fields`, `the_model_pane_lists_models_and_reverses_the_chosen_level` (view, from the buffer `draw` returns), and `the_model_choice_is_optional_in_the_index_both_ways`; the start-field, launch, and persistence tests were seen failing against a broken build. Live: the real `koteli` in a pty against a scratch `kotelid` and the scripted stub (`architect` read-only, `zz-thinker` = `stub-large` with `reasoning = ["low", "high"]`): `/models`, ↑, →, →, Enter showed `Model: stub-large · high.`, the input title `Ask (stub-large · high)`, and after `hello` the stub logged `request model=stub-large reasoning_effort=high`, offered no `write_file` (the role's read-only tools held), and the footer read `stub-large · high · 0s`; daemon and stub stopped, scratch `daemon.json` removed. Docs and `CHANGELOG.md`; the gate passed (all 12 steps, tests per package for disk space).

#### T-188: I-043 S2 — send the reasoning effort to each provider
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure
- **Desc**: map each level onto the OpenAI-compatible, Anthropic, and Gemini requests, with `off` sending nothing, checked against each provider's documentation.
- **Acceptance passed** (2026-11-19): `a_reasoning_level_is_sent_as_reasoning_effort` (top-level `reasoning_effort` low/medium/high), `a_reasoning_level_turns_on_adaptive_thinking_at_that_effort` (`thinking: {type: "adaptive"}` + `output_config.effort`, no `temperature`, no `budget_tokens`), `a_reasoning_level_becomes_the_models_thinking_setting` (Gemini 3 `thinkingLevel`; `gemini-2.*` `thinkingBudget` 1,024/8,192/24,576); each also asserts `off` and no level send nothing, and each was seen failing with the level dropped. Shapes follow the providers' documentation (OpenAI Chat Completions reference, Anthropic Messages thinking and effort, Gemini thinking guide); the plan's Anthropic token budget was replaced by adaptive thinking with `effort`, since current models refuse `budget_tokens`. Live provider calls not run: they spend money and need the user's approval (UNVERIFIED). Docs and `CHANGELOG.md`; the gate passed (all 12 steps, tests per package for disk space).

#### T-187: I-043 S1 — choose a turn's model and reasoning effort over the wire
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol, core, infrastructure, application, docs
- **Desc**: add optional `model_profile` and `reasoning_effort` (`off | low | medium | high`) to `chat_agent.start`, a `reasoning` list to `agents.toml` profiles and `AgentProfileEntry`, and the effort to the backend request context; the daemon takes the backend from `model_profile` and keeps permissions and prompt from `profile`, refuses an unknown profile or an undeclared level, and reports that it supports overrides ([plan](../.agents/plans/2026-11-19-tui-model-picker.md)).
- **Acceptance passed** (2026-11-19): `a_model_override_answers_with_its_model_and_keeps_the_roles_tools_and_prompt` (the override's model and context window answer; the role's read-only tools and prompt stay), `an_undeclared_level_or_unknown_model_profile_is_refused` (typed `UndeclaredReasoning` naming the profile, level, and `agents.toml`; `UnknownProfile`; `off` always accepted), `every_model_call_of_a_turn_carries_its_reasoning_effort` (a recording model sees the level on both calls of a tool-using turn, through the guidance wrapper; none when unset), `the_request_reasoning_effort_reaches_the_provider_conversation`, `reasoning_keeps_known_levels_sorted_once_and_never_drops_the_roster`, `every_profile_entry_reports_its_reasoning_levels_as_the_override_signal`, and the protocol round-trip tests (old payloads decode, `max` is refused, an empty `reasoning` list still crosses the wire); each seen failing against a deliberately broken build. Capability decision: `AgentProfileEntry.reasoning` is `Some` from an override-capable daemon. Docs ([design](../docs/agents/conversational-agent.md#choosing-the-model-and-thinking-level), [`reasoning` key](../docs/architecture/configuration.md#agentstoml-and-prompts)) and `CHANGELOG.md`. Gate: steps 1–4 in one run; steps 5–12 per package (the full run's step 5 ran out of disk), all passed. The GUI's two `None` literals UNVERIFIED locally (the gate excludes it).

### I-042 Export a delegated task as an OpenTelemetry trace (closed 2026-11-19)

#### T-186: I-042 S3 — see a live delegated task's trace in a real collector
- **Status**: ✅ done | **Priority**: medium | **Area**: docs, live check
- **Desc**: run one delegated task through the [live delegation check](../.agents/skills/live-check-delegation/SKILL.md) with `[telemetry] otlp_endpoint` pointed at a local OpenTelemetry Collector (`otelcol` with an OTLP/HTTP receiver and the `debug` exporter), and record the spans it received in the [observability](../docs/operations/observability.md#trace-export) page.
- **Acceptance passed** (2026-11-19): a scratch daemon and the stub model delegated `notes.md` with `[telemetry] otlp_endpoint` pointed at `otelcol` 0.165.0 (OTLP/HTTP receiver, `debug` exporter); the task merged, `/metrics` read 14 exported and 0 dropped, and the collector received one trace of 14 spans nesting `chat.turn` → `task` → `attempt` → `agent` → two `model.call` and one `tool.call`, and `attempt` → `workflow` → six `check`, with no path, file text, request, or key in its log; recorded in the [live check](../docs/operations/observability.md#live-check-2026-11-19). The first run found one `model.call` per think loop, fixed in #365. Jaeger and Tempo UNVERIFIED.

#### T-185: I-042 S2 — export a delegated task as an OTLP trace
- **Status**: ✅ done | **Priority**: medium | **Area**: application, infrastructure, kotelid
- **Desc**: build the accepted [design](../docs/operations/observability.md#trace-export-design): fold journal events and each task's recorded timing into spans, post them as OTLP/HTTP JSON with the existing `reqwest` when `[telemetry] otlp_endpoint` (or `OTEL_EXPORTER_OTLP_ENDPOINT`) is set, bounded, with exported and dropped counters on `GET /metrics`.
- **Acceptance passed** (2026-11-19): `a_delegated_task_reaches_the_collector_as_one_nested_trace` (a real runtime, worker, and factory with a scripted model, inside a published chat turn, exporting to a local fake OTLP receiver) receives one trace nesting `chat.turn` → `task` → `attempt` → `agent` → `model.call`/`tool.call` and `attempt` → `workflow` → `check`, and no description, path, file content, or prompt text; `a_refusing_collector_costs_spans_never_the_task` merges the task with 0 exported and the refused spans counted. Each was seen failing against a deliberately broken build (the task span detached, the description exported, refused spans counted as exported). Fold, queue, OTLP encoding, config (the resolver never reads the environment; only `kotelid` adds the fallback), and metrics have unit tests; `/metrics` of a daemon with no endpoint has no trace counters. Docs, the Observability rows, and `CHANGELOG.md` updated; the gate passed (12 steps; the first run's `orchestration_benchmark` failed once on its `no_progress_stops` log count and passed in four solo runs and two full runs, cause UNVERIFIED).

#### T-184: I-042 S1 — design OpenTelemetry trace export
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (observability)
- **Desc**: in the [observability](../docs/operations/observability.md) page, design exporting a delegated task as an OpenTelemetry trace: evidence with code citations (where turns, tasks, attempts, model calls, tool calls, checks, and commits start and end; what the journal and timing record), options, the span tree and attributes, configuration, redaction, cost when off, constraints, unknowns, and a recommended S2 with observable acceptance.
- **Acceptance passed** (2026-11-19): the [trace export](../docs/operations/observability.md#trace-export-design) section has the evidence, options, span tree, allowlist, configuration and cost, constraints, unknowns, and S2's acceptance; the user chose "confirm recommendation" (option B, no new dependency; allowlist without target paths; the `[telemetry] otlp_endpoint` key, approved as a config addition); `check_docs.py` and the link check pass.

### I-041 Ask the delegating human mid-task (closed 2026-11-19)

#### T-183: I-041 S3 — live check of asking the delegating human
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (adaptive orchestration), live check
- **Desc**: run one delegated task through the [live delegation check](../.agents/skills/live-check-delegation/SKILL.md) whose stub worker asks `ask_human`, answer it from the chat, and record the commands and output in the adaptive-orchestration page.
- **Acceptance passed** (2026-11-19): the [live check](../docs/core/adaptive-orchestration.md#live-check-2026-11-19) records the prompt reaching the chat, the typed answer delivered over `chat_agent.confirm`, the worker writing it into `notes.md`, the task `Merged`, the `task status` attempt line and JSON `questions`, and both daemon log lines; a control through `ask --yes` read `approved` and still merged. Scratch daemon and stub stopped; `~/.koteli/daemon.json` untouched.

#### T-182: I-041 S2 — a worker asks the delegating human mid-task
- **Status**: ✅ done | **Priority**: medium | **Area**: core, agents, application, protocol
- **Desc**: build the accepted [design](../docs/core/adaptive-orchestration.md#asking-the-delegating-human-mid-task-design): an `ask_human` worker tool over the delegating turn's confirmation channel, 2 questions per task, 300 s each off the deadline, and an optional per-attempt `questions` field shown in `task status`. Plan: [2026-11-19-ask-human](../.agents/plans/2026-11-19-ask-human.md).
- **Acceptance passed** (2026-11-19): `a_worker_asks_the_delegating_human_and_continues_with_the_answer` and `a_worker_whose_question_goes_unanswered_goes_on_after_the_limit` (a real runtime, the real worker and factory, a scripted model) failed first with `unknown tool: ask_human`, then pass: the answer reaches the worker's next turn and the attempt records the question, reply, and wait (human wait above zero); with no reply the worker goes on after the limit and the task merges. The tool's limits and reply table, the asker's lookup and limit, the factory's offering and per-task count, a failed attempt keeping its questions (seen failing against a broken recorder), record and wire compatibility, and `TaskAttempt::line` (every client's attempt row) have unit tests. Docs, the AO6 row, and `CHANGELOG.md` updated; the gate passed (12 steps, with `CARGO_INCREMENTAL=0` after the disk filled). The daemon log lines are seen live in S3.

#### T-181: I-041 S1 — design asking the delegating human mid-task
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (adaptive orchestration)
- **Desc**: in the [adaptive orchestration](../docs/core/adaptive-orchestration.md) page, design how a delegated worker asks the human whose chat delegated it: evidence with code citations (the completion gate's channel, `AskAgent`, steering's wait clock and limit, per-attempt human wait), options, limits on asking, the no-answer and no-human cases, constraints, unknowns, and a recommended S2 with observable acceptance.
- **Acceptance passed** (2026-11-19): the [asking the delegating human mid-task](../docs/core/adaptive-orchestration.md#asking-the-delegating-human-mid-task-design) section has the evidence, options, limits, no-answer cases, readers, constraints, unknowns, and S2's acceptance; the user chose "confirmed recommendation" (option A, the recommended limits, and the optional `questions` field, approved as a persisted and wire addition); `check_docs.py` and the link check pass.

### I-040 Route a budgeted task down to a cheaper model (closed 2026-11-19)

#### T-180: I-040 S3 — live check of routing by cost
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (model router), live check
- **Desc**: run one delegated task through the [live delegation check](../.agents/skills/live-check-delegation/SKILL.md) with two priced stub profiles and a `budget-usd` too small for the routed one, and record the commands and output in the model-router page.
- **Acceptance passed** (2026-11-19): with `[agent.build]` on `stub-dear` ($10/M, `budget-usd = 0.25`) and `[agent.balanced]` on `stub-cheap` ($0.40/M), the task ran on `balanced` and merged; `task status` showed `Routed | balanced, down from build: … 25000 tokens on stub-dear, 625000 tokens on stub-cheap`, `get_task` carried `plan.routed`, and the daemon logged `task model routed … routed_down_from="build" model=stub-cheap`; without `balanced` the same task showed `Routed | -` on `stub-dear` ([live check](../docs/operations/model-router.md#live-check-2026-11-19)).

#### T-179: I-040 S2 — route a budgeted task down to a cheaper model
- **Status**: ✅ done | **Priority**: medium | **Area**: application (model router), protocol, clients
- **Desc**: build the accepted [routing by cost](../docs/operations/model-router.md#routing-by-cost-design): before each worker attempt, when the tightest `budget-usd` caps the routed model below the attempt's token limit, run it on the dearest declared, priced, cheaper `fast`/`balanced`/`powerful` or own profile that gets the full limit (else the one with the largest cap, when larger); record it as the optional `plan.routed`, shown in `task status`, `get_task`, the TUI and GUI details, and the daemon log (`routed_down_from`).
- **Acceptance passed** (2026-11-19): a test seen failing first; a task with `budget-usd = 0.25`, a priced `powerful` route, and a cheaper priced `fast` profile runs on `fast` with the full limit instead of `powerful` capped at 25,000 tokens; a risk route, an unpriced model, a budget covering a full attempt, and no cheaper candidate stay as today; docs, the Model Router rows, and `CHANGELOG.md` updated; gate passes (12 steps). The `task model routed` log line from a live daemon is left to S3.

#### T-178: I-040 S1 — design routing by cost
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (model router)
- **Desc**: in the [model router](../docs/operations/model-router.md) page, design routing a delegated task by cost: evidence with code citations (routing order, `escalate`, `budget-usd`, `[prices]`, usage records), options, constraints, unknowns, and a recommended S2 with observable acceptance.
- **Acceptance passed** (2026-11-19): the [routing by cost](../docs/operations/model-router.md#routing-by-cost-design) section has the evidence, options, constraints, recommendation, and unknowns; the user chose "Accept" (candidates A, trigger 1) and "R1: plan.routed" (an optional persisted and wire field, approved); `check_docs.py` and the link check pass.

### I-039 Journal task lookups without a scan (closed 2026-11-19)

#### T-177: I-039 S3 — rows waiting on evidence, a request, or a host carry the user's deferral
- **Status**: ✅ done | **Priority**: medium | **Area**: dev (gaps ledger)
- **Desc**: present the evidence for Ordered plan steps (S6), a parent's staged sub-task work across its retry, audit retention and the per-task denial cap, and Podman, with a proposed class or deferral each; record the user's choices in the [release scope](gaps.md#release-scope).
- **Acceptance passed** (2026-11-19): the user chose "Defer past release" for S6 (two recorded runs: plans of at most 2 steps, 0 re-planned) and for staged work across a retry (no sub-task passed in either run), "Defer both" for audit retention and the denial cap (no request; 0 `SecurityDecision` records in the 4 local journals), and "Defer Podman" (not installed here; rootful Docker verified in I-023 S1); each is recorded in the release scope.

#### T-176: I-039 S2 — a task lookup reads only the journal segments since the task's creation
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure (event journal), docs (event system)
- **Desc**: build the accepted [design](../docs/core/event-system.md#task-lookups-without-a-scan-design): `FileEventJournal` remembers each `TaskCreated`'s and `AgentSpawned`'s cursor (forgotten when retention deletes its segment); a lookup whose records left the cache reads the segments from that cursor on, on `spawn_blocking`; an unknown id still reads every segment. No trait, wire, persisted, or config change.
- **Acceptance passed** (2026-11-19):
  - `a_task_whose_creation_left_the_cache_is_read_from_its_creation_segment_on` seen failing on the old code (it returned a record planted in an earlier segment: 3 ids, not 2), then passing; `starts_in_segments_retention_deleted_are_forgotten` seen failing with the pruning call commented out; `a_segment_read_leaves_the_async_thread_free` (current-thread runtime, a 200 000-line segment) seen failing with the read made inline ("the timer fired only after the segment read ended"); `a_task_from_before_a_restart_is_still_found_in_every_segment` passes on both.
  - `measure_lookups_on_a_full_journal` (ignored, release, btrfs, 316 479 records, 250 MiB, 32 segments), same test on both: a task created three segments before the newest 1.242 s before, 148 ms after (122 records both); the first task, whose span is every segment, 1.256 s before, 1.217 s after; from the cache 0.14 ms before, 0.12 ms after; its agent 1.228 s before, 126 ms after.
  - `cargo clippy -p koteli-infrastructure --all-targets -- -D warnings` clean; `cargo test -p koteli-infrastructure` 501 passed, 1 ignored. UNVERIFIED: a live daemon delegation whose root task's creation left the cache (the journal-level lookup is what it calls, through `EventService::task_history`).

#### T-175: I-039 S1 — design task lookups that do not scan every journal segment
- **Status**: ✅ done | **Priority**: medium | **Area**: docs (event system), infrastructure (event journal, read-only)
- **Desc**: in the event-system page, design how `events_for_task` and `events_for_agent` answer without parsing every segment once a task's creation left the cache.
- **Acceptance passed** (2026-11-19, the user: "accept the S1 design, start S2"): the [design](../docs/core/event-system.md#task-lookups-without-a-scan-design) holds the evidence with code citations, the measurement's command and output (1.24 s per missed lookup at 250 MiB), six options, the recommended shape and S2's acceptance, constraints, unknowns; it corrected the proposal's production-caller list (#346).

### I-038 In-scope Partial rows say what the pre-release still needs (closed 2026-11-19)

#### T-174: I-038 S3 — rows whose missing parts their designs decided against are reconciled
- **Status**: ✅ done | **Priority**: medium | **Area**: dev (gaps ledger)
- **Desc**: present Rate limiting, Commit proposal + merge's unpublished events, and Execution snapshots and store with what their designs decided; record the user's class or deferral.
- **Acceptance passed** (2026-11-19): the user chose, by AskUserQuestion, "Done" for Rate limiting (its design fixed the defaults with no config key, left authenticated connections uncapped, and rejected a request rate), "Done, events declared-only" for Commit proposal + merge (the accepted decision keeps `CommitRejected` unpublished), and "Defer resuming" for Execution snapshots and store (added to the release scope's partial-deferral table). Each row quotes the choice. `check_docs.py`, `check_markdown_links.py`, `check_agent_files.py` passed.

#### T-173: I-038 S2 — the three unchecked release-scope rows are checked
- **Status**: ✅ done | **Priority**: medium | **Area**: dev (gaps ledger), docs where a row's page disagrees with the code
- **Desc**: hold Parallel execution, Structural memory (tree-sitter), and Prometheus/metrics endpoint against their owning pages and the code; each becomes Done, or Partial naming what is missing, with code paths and a command run cited; the release scope's "rows to check" paragraph is removed.
- **Acceptance passed** (2026-11-19):
  - Parallel execution → Done: `dispatch_pending` (`crates/core/src/runtime/dispatch.rs`) dispatches up to `workers` (`Scheduler::new(config.workers)`, `bootstrap.rs`); `cargo test -p koteli-core --lib scheduler::` 7 passed (`orchestration_task_can_yield_capacity_without_leaving_running_state` holds a second task at limit 1 until the first yields); `cargo test -p koteli-core --lib a_commit_tells_each_running_task` 2 passed (two and three tasks running at once).
  - Prometheus/metrics endpoint → Done: a scratch `kotelid` scrape after one chat turn served 21 families, every one documented; the only documented ones absent were `koteli_task_cost_usd` and `koteli_task_unpriced_tokens`, which the page says are absent without prices; `cargo test -p kotelid metrics::` 13 passed, including the priced case. The page's Future "Metrics Collection" list is untracked.
  - Structural memory (tree-sitter) → removed: its page (`semantic-memory.md`, Future) designs no structural tier, and the code graph it described is tracked by the Semantic Analysis rows.
  - `check_docs.py`, `check_markdown_links.py`, `check_agent_files.py` passed.

#### T-172: I-038 S1 — a failed journal append shows on `GET /metrics`
- **Status**: ✅ done | **Priority**: medium | **Area**: application (daemon), kotelid (metrics), docs
- **Desc**: `GET /metrics` serves `koteli_journal_failed_appends_total`, the count `FileEventJournal::failed_appends()` already keeps, as the [durable journal design](../docs/core/event-system.md#durable-journal-design) says; absent when the daemon has no durable journal. No wire or persisted change.
- **Acceptance passed** (2026-11-19):
  - `metrics::tests::journal_failed_appends_are_a_counter_only_with_a_durable_journal` seen failing against a stub (`left: ""`), then passing. `http::tests::metrics_count_failed_journal_appends_only_with_a_durable_journal`: a daemon with a home serves the counter at 0, one without serves none; seen failing with the bootstrap wiring removed. `event_journal::tests::a_failed_append_is_counted_and_the_next_one_retries` pins the count the metric reads (it already held).
  - Scratch `kotelid` (offline mock profile, ports 42237/42238): at start `koteli_journal_failed_appends_total 0`; with a directory in place of the first segment a chat turn moved it to `2` while `koteli_events_total` stayed `0`, logging `an event was not journaled ... File exists (os error 17)` twice; after removing it the next turn was journaled (`koteli_events_total 2`, segment created) and the counter stayed `2`.
  - Full gate passed. Not counted (documented limit): a failed periodic sync, which is logged only.

### I-037 Recover an interrupted rollback at daemon start (closed 2026-11-19 on S1; S2 cancelled: no daemon path calls `rollback`, a chat undo commits)

#### T-171: I-037 S1 — an interrupted rollback is undone at daemon start
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (repository), application (bootstrap log), docs
- **Desc**: a filesystem `rollback` writes the version-1 manifest with operation `rollback` and its `snapshot` (no `proposal`; a commit's manifest is byte-equal to before) before staging, crash points at each step, and a synced `done` marker after its last install; `recover_interrupted` undoes an unfinished rollback per file with the commit's undo (the current tree as the "old" side) or keeps a finished one (`RollbackUndone`, `RollbackFinished`, logged by `kotelid` at `warn` with the snapshot and restored paths). A rollback that finds a directory, or a path that is not a regular file, where it restores or deletes writes no manifest and stays refused.
- **Acceptance passed** (2026-11-19):
  - Fault-injection tests stop a rollback at `manifest`, `staged`, `backup-0`, `backup-1`, `install-0`, `install-1`, and `installed`: recovery leaves the project byte-equal to before the rollback, a second run is a no-op, and a plain open works again; stopped at `done`, the rollback's result stays. A file edited after the stop, or a missing backup, refuses with nothing changed; a rollback replacing a directory still refuses with `InterruptedTransaction`; the rollback manifest's JSON is pinned and the commit manifest's pinned JSON is unchanged.
  - Seen failing against five deliberately broken implementations: no manifest written (3 tests), a rollback's `done` ignored, an empty `proposal` serialized, a deletion's backup not named, a manifest for a replaced directory (1 test each).
  - `cargo test -p koteli-infrastructure --lib repository::filesystem`: 46 passed. Full gate: 12 steps passed. UNVERIFIED until S2: a real `kotelid` stopped during a chat undo.

### I-036 A commit conflict is resolved by the system, not retried from scratch (closed 2026-11-19 on its exit criteria; no feedback)

#### T-170: I-036 S3 — a change whose written file moved on elsewhere is merged, checked again, and committed
- **Status**: ✅ done | **Priority**: high | **Area**: core (merge, repository, runtime), infrastructure (workflow)
- **Desc**: `koteli_core::merge::merge3`, a line-level three-way merge written here (prefix/suffix trim, then an LCS bounded at 4M cells); the overlay keeps the bytes of each read or first-written file of at most `MERGE_BASE_MAX_BYTES` (32 KiB, `BASE_BYTES_CAP` 4 MiB in all) and hands `change_bases` to the workflow through `AgentOutput::bases` and `Proposed::bases`; when only written files moved on and each merges, `rebase` (`crates/infrastructure/src/workflow.rs`) bases the change on the current version, validation runs on the merged bytes, a passed soft `rebased` check is listed first, and `WorkflowResult::Committed::rebased` hands the merged changes to the runtime, which records their hashes as the committed files. One merge per attempt (the design said at most two; changed so the completion gate never asks twice).
- **Acceptance passed** (2026-11-19):
  - Seen failing first: merge table tests (against a stub, and a break taking ours on overlap); the workflow merge tests on the old `writes_unchanged`; the runtime test on the agent's hash (`left: … b20ab0…`, `right: … 2dac97…`); breaks caught: a missing base skipped, merging when reads moved on, the overlay not keeping a read's bytes, an empty `rebased`.
  - Scratch daemon, stub holding the worker while `src/lib.rs` was edited outside the daemon: edit in another region → one attempt `committed` with `rebased` passed first, verification `PARTIAL` (before the runtime fix it read `STALE`), the file holding both edits; edit at the same place → attempt 1 `retried` with `writes_unchanged` failed (`workflow_ms 0`), attempt 2 `committed`.
  - Full gate: 12 steps passed.

#### T-169: I-036 S2 — a written file that moved on fails a retryable `writes_unchanged`
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure (workflow), core
- **Desc**: `stale_writes` (`crates/infrastructure/src/workflow.rs`) fails `writes_unchanged` (hard, not fatal) before validation for a written file whose base no longer matches its `old_hash` (or a created file that now exists); a `MergeConflict` from `propose_change`/`commit` maps to the same check after the passed checks. `WRITES_CHECK` in `koteli_core::workflow`; `no_progress` ignores it. The lock-held recheck stays reads-only: a test against a version without it showed the repository's own check covers writes.
- **Acceptance passed** (2026-11-19):
  - Five workflow tests and one `no_progress` row, seen failing first (four on the old `Err(MergeConflict)`, one on `Some((1, 2))`); breaks caught: a create never conflicting, a commit conflict staying an error.
  - Scratch daemon (stub model holding the worker 20 s, `src/lib.rs` edited outside the daemon meanwhile): `ask` printed `task … Merged`; the daemon logged `state=FAILED failed=["writes_unchanged"]` then `retrying task after validation failure attempt=1 retries=3`; `task status --output json` showed attempt 1 `retried`, `workflow_ms: 0`, checks `[writes_unchanged: failed]`, attempt 2 `committed`; the file held both the outside edit and the worker's marker.
  - Full gate: 12 steps passed.

#### T-168: I-036 S1 — design resolving commit conflicts
- **Status**: ✅ done | **Priority**: high | **Area**: docs (consistency model)
- **Desc**: The [commit conflict resolution design](../docs/core/consistency-model.md#commit-conflict-resolution-design): a conflict on a file the task read retries and continues; one on a file it wrote fails the task at once (`RepoError::MergeConflict` is an error, not a check, so `handle_task_failure_as` does not retry it, and the checks are dropped). Options R0–R4 and base-byte sources B1–B2; recommended R1 (`writes_unchanged`, retryable) then R2 (system line merge with re-validation, base bytes kept by the overlay).
- **Acceptance passed** (2026-11-19):
  - Seen in two throwaway tests (reverted): the driver over an `InMemoryRepository` whose written file moved on printed `result = Err(Repository(MergeConflict { path: "src/lib.rs", ... }))`; the runtime with that result printed `max_retries=3 final=Failed`.
  - `check_markdown_links.py`, `check_docs.py`, `check_agent_files.py` pass.
  - The user accepted: "S2 then S3, write the merge here, 32 KiB cap".

### I-035 A third recorded real-model run answers the deferred questions (closed 2026-11-19 on its exit criteria; the user declined the paid run for now)

#### T-167: I-035 S1 — the benchmark scorecard counts I-034's decisions
- **Status**: ✅ done | **Priority**: medium | **Area**: application (benchmark)
- **Desc**: `Signals` gains `budget_warnings`, `warned_finished`, `no_progress_stops`, and `budget_refusals`, counted from the decision log lines by `SignalCounter` (was `PushBackCounter`, now reading `koteli_core` and `koteli_application` targets too) and from the runtime's attempts; the cell becomes `p/e/o/r/l/a/s/w/f/n/u` in the offline and live tables, and the JSON scorecard names each. Test-only; no product format change.
- **Acceptance passed** (2026-11-18):
  - Seen failing first: the offline benchmark failed on "high-risk, defect on every attempt" with `no_progress_stops: 1` against an expectation of none, the run's real stop being counted; the expectation now says one. `the_signal_counter_counts_each_decision_line_and_keeps_the_warned_tasks` caught a real bug (a `&str` task field kept its quotes), fixed with `record_str`. Breaks each caught: ignoring `koteli_core` lines, counting a repeated warning twice, counting a budget failure as finished.
  - The offline table prints the new cell: `one low-risk file | 0/0/0/0/0/0/0/0/0/0/0`, `high-risk, defect on every attempt | 0/0/0/0/0/0/0/0/0/1/0`, `… pushed back, then retried | 1/1/0/0/0/0/0/0/0/0/0`.
  - Full gate: 12 steps passed (a first run failed on `the_scorecard_names_the_model_and_every_metric_but_never_the_key`, which pins the JSON signals and now names the four new ones).
  - Not seen: `w`, `f`, and `u` from a whole delegation offline (no scripted scenario spends 80 % of its budget or runs out of time); covered by the counter's unit tests, and the paid run is what they are for.

### I-034 A task failing without progress, or running out of budget, is re-evaluated by the system (closed 2026-11-18 on its exit criteria; feedback: accepted the S1 design unchanged)

#### T-166: I-034 S4 — a retry the time or tokens left cannot cover is refused
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application
- **Desc**: time: `re_evaluation::cheapest_attempt_time` and `unfit_for_time` in the runtime fail the task with `BudgetExceeded { kind: Duration }` before a retry is queued; tokens: `TaskSpend::cheapest_attempt` and the factory's `UnfitRetry` refusal, a `BudgetRefusal`, so the attempt fails `budget` and is not retried. Resumed attempts are exempt. The runtime's generic failure tail is now `fail_now`, shared by both paths. No format change.
- **Acceptance passed** (2026-11-18):
  - Seen failing first, by breaks each caught: the time check off (`a_retry_the_time_left_cannot_cover_is_refused_as_a_budget_failure`), human waits counted (`the_cheapest_attempt_time_counts_whole_attempts_without_human_waits`), the last attempt instead of the cheapest (`the_cheapest_attempt_is_the_fewest_tokens_one_attempt_spent`), the token check off and the refusal not a budget one (`a_retry_the_budget_left_cannot_cover_is_refused_as_a_budget_failure`). Successes: `a_retry_the_time_left_covers_runs`, the factory test's 11 000-of-9 000 case.
  - `cargo test -p koteli-core -p koteli-application -p koteli-agents`: all passed. Full gate: 12 steps passed.
  - Live (tokens), a scratch daemon on a stub copy whose worker calls report 60 000 tokens and whose change fails a test: attempt 1 spent 119.9k and was rejected; the factory logged `retry refused: the budget cannot cover another attempt … left=80000 cheapest=120000`; attempt 2 is `failed (budget); agent 0ms`, with no model call; the report said "the task's token budget has 80000 tokens left, fewer than its cheapest attempt spent (120000), so another attempt was not started".
  - Not seen live: the time half (a delegated task has 600 s, so it needs an attempt over 300 s); covered by the runtime test with real 600 ms attempts against a 1 s budget.

#### T-165: I-034 S3 — a worker past 80 % of its token budget is told once to write now
- **Status**: ✅ done | **Priority**: medium | **Area**: agents
- **Desc**: `WorkerLoopObserver::with_budget_warning` queues one message after the tool round that crosses `BUDGET_WARNING_PERCENT` (80) of the attempt's `max_tokens`, delivered with the next model turn through `take_user_messages`; the daemon logs `budget warning sent`. No format change.
- **Acceptance passed** (2026-11-18):
  - Seen failing first: `a_worker_past_most_of_its_token_budget_is_told_once_to_write_now` failed with no warning (`left: 0, right: 1`). Breaks each caught by it: warning every turn, warning at 40 %, never delivering it, not wiring it in `worker/mod.rs`.
  - `cargo test -p koteli-agents`: 136 passed, 0 failed. Full gate: 12 steps passed.
  - Live, a scratch daemon on a stub copy whose worker calls report 170 000 tokens of the 200 000 budget: the daemon logged `budget warning sent … spent=170000 budget=200000`, and the stub saw "You have used 170000 of this attempt's 200000 tokens (85%). Write your change …" on the worker's next call. The task then failed `budget` at 339.9k (the stub reports 170 000 again), as scripted.
  - Not measured (UNVERIFIED): whether a real model writes its change after the warning; needs a paid run (the design's unknown).

#### T-164: I-034 S2 — two attempts failing the same way on one model stop the retries
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application
- **Desc**: `re_evaluation::no_progress` over the recorded attempts; the runtime ends the task `RetryExhausted` before a retry when it fires; `task status` derives `verification_detail` ("retries stopped early: …") and the delegation report adds "Retries stopped by the system: …". No wire or persisted change (the user chose `RetryExhausted` with text, 2026-11-18).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: `a_repeated_failure_stops_the_retries_before_the_budget_runs_out` failed before the runtime change (`left: [Retried, Retried, Retried, Failed(Checks)]`). Breaks each caught: ignoring the model or a refused gate (`a_change_of_failure_model_or_cause_is_not_a_repeat`), ignoring messages (`a_changing_failure_keeps_retrying`), the detail on any state (`a_task_whose_retries_stopped_early_says_why`), no report line (`a_report_says_when_the_system_stopped_the_retries`).
  - Changed expectations: the offline benchmark's "high-risk, defect on every attempt" now ends after 1 retry and 2 reviews instead of 3 and 4 (the feature's effect); `a_risk_a_rejected_change_raised_carries_into_the_retry_and_never_drops` now gives its two rejections different messages, since identical ones stop the retries.
  - `cargo test -p koteli-core -p koteli-application -p koteli-agents`: all passed. Full gate: 12 steps passed.
  - Live, a scratch daemon on a stub copy whose marker is a test that always fails (a hard `TypeCheck` failure is fatal and never retried, seen first): the task ended `RetryExhausted` after 2 of its 4 allowed attempts; the daemon logged `retries stopped: no progress … earlier=1 last=2 retries=3`; `task status` showed `Verification | FAILED (retries stopped early: attempts 1 and 2 failed the same checks the same way)`, also after a daemon restart; the report said "Retries stopped by the system: attempts 1 and 2 failed the same checks the same way on the same model, so another attempt was not started."
  - Not seen live: a stop after an `escalate` chain (covered by the model case of the rule's table test).

#### T-163: I-034 S1 — design progress and budget re-evaluation triggers and escalation
- **Status**: ✅ done | **Priority**: medium | **Area**: docs/core
- **Desc**: a design section on [adaptive orchestration](../docs/core/adaptive-orchestration.md#runtime-adaptation): the progress and budget facts recorded per attempt today and those to add, trigger rules and their risks, actions (re-plan, escalate, ask) and the downgrade rule, readers, wire and persisted effects, unknowns, and a recommendation with build slices.
- **Progress** (2026-11-18): drafted as [re-evaluation from progress and budget (design)](../docs/core/adaptive-orchestration.md#re-evaluation-from-progress-and-budget-design), each code fact checked against the code; doc checks pass. Finding: the `escalate` profile chain already moves each rejected retry to a stronger model, so the design recommends a no-progress stop (P), an in-attempt budget warning (B1), and refusing a retry that cannot fit (B2), and not mode escalation. The user accepted the recommendation 2026-11-18 ("P + B1 + B2", P ending as `RetryExhausted` with the reason in text).

### I-033 A task's verification state says when its evidence is stale, conflicting, or unknown (closed 2026-11-18, feedback: "accept your recommendation" after S1, closed on its exit criteria)

#### T-162: I-033 S4 — a merged task whose committed files changed shows STALE
- **Status**: ✅ done | **Priority**: medium | **Area**: core/protocol/application/clients
- **Desc**: the task record keeps each committed file's path and hash (optional field, approved 2026-11-18); `task status`, `task list`, and the clients show `STALE` with a `verification_detail` (optional wire field, approved 2026-11-18) when a committed file changed or is gone. Plan: [S4 plan](../.agents/plans/2026-11-18-verification-stale.md).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: in core, keeping no committed files at the commit failed `a_merged_task_keeps_its_committed_files_across_a_restart`, as did the finished record dropping them and a restart not restoring them; deletions never counting failed `only_committed_files_whose_content_changed_are_stale`; always writing the field failed the bare-record test. In the task service, the list never overlaying, any state going stale, and a deleted file read as unreadable each failed a test. In the clients, the CLI and TUI task details showing the plain label failed their new tests.
  - `cargo test` over koteli-core, koteli-infrastructure, koteli-application, koteli-protocol, koteli-cli, koteli, kotelid: 294 + 481 + 446 + 58 + 88 + 732 + 61 passed (plus integration binaries), 0 failed. Full gate: 12 steps passed after `cargo clean` (a first run failed at Clippy `too_many_arguments` on `DaemonApplication::new`; the task service now takes the repository from `WorkspaceService::base` instead of a new parameter, rechecked live: `STALE (was VERIFIED; changed since: src/e.rs)`).
  - Live, a scratch daemon on the live-check stub: task A on `src/d.rs` merged `VERIFIED`; after an outside edit of `src/d.rs`, `task status` showed `Verification | STALE (was VERIFIED; changed since: src/d.rs)` and `task list` showed `STALE` (the listing took 191 ms, CLI start included, over 7 tasks); after a daemon restart it still showed `STALE`, and the record held `committed: [{path: src/d.rs, hash: …}]`; undoing the edit brought `VERIFIED` back.
  - Seen: records from builds before this one carry no `committed`, so those tasks keep their earned state even after their files changed (the scratch project's older tasks).
  - Not seen (UNVERIFIED): the GUI task detail (GPUI cannot open a window here; it calls the same tested `verification_line`); a read error other than a missing file (keeps the earned state; covered by reading the code only).

#### T-161: I-033 S3 — a contested review finding makes the verification state CONFLICT
- **Status**: ✅ done | **Priority**: medium | **Area**: core
- **Desc**: `VerificationState::Conflict` sits between `Failed` and `Unverified`; `verification::assess` returns it when no check failed and the attempt recorded a `ReviewDispute` check (a finding and the implementer's dispute both quoting the change). A passed completion gate merges it but keeps the state ([design](../docs/semantic/verification-model.md#recommended-shape)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: with the variant but without the rule, `a_contested_finding_makes_the_state_conflict` (`left: Partial`, `right: Conflict`) and `the_states_order_weakest_first` (`left: Unknown`, `right: Conflict`) failed. Two existing tests pinned the old `PARTIAL` for a contest (`dispute::tests::a_grounded_dispute_turns_a_standing_unmet_into_a_contest_for_a_human`, `a_contested_finding_is_quoted_with_both_sides` in the report); both now assert `CONFLICT`, the accepted change.
  - `cargo test -p koteli-core -p koteli-infrastructure -p koteli-application -p koteli-protocol`: 290 + 481 + 444 + 57 passed (plus integration binaries), 0 failed. Full gate: 12 steps passed.
  - Live, a scratch daemon on a stub copy that reviews (criterion 1 unmet on the marker line) and disputes once on the retry, over a high-risk `src/auth/session.rs`: attempt 1 was sent back by the review, attempt 2 disputed it and the review stood, the gate asked and `ask --yes` approved; `task status` showed `Verification | CONFLICT`, `Check ReviewDispute | skipped (criterion contested: …)`, and `Check CompletionGate | passed (approved by the human in chat session … at CONFLICT)`; the report said `merged: its change is committed (verification CONFLICT)`, `Verification (by the system): CONFLICT (skipped: ReviewDispute)`, and "High-risk change merged at CONFLICT because a human approved it".
  - Not seen live: an elevated-risk contest merging at `CONFLICT` without a question (the stub cannot write an elevated-risk file); covered by the reviewer's existing elevated-risk contest test, which records the same check.

#### T-160: I-033 S2 — a check that ran out of time makes the verification state UNKNOWN
- **Status**: ✅ done | **Priority**: medium | **Area**: core
- **Desc**: `VerificationState::Unknown` sits between `Unverified` and `Partial`; `verification::assess` returns it when no check failed and a skipped check's run timed out, so a check that gave no verdict no longer reads like one turned off ([design](../docs/semantic/verification-model.md#recommended-shape)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: with the variant but without the rule, `a_check_that_ran_out_of_time_makes_the_state_unknown` and `the_states_order_weakest_first` failed (`left: Partial`, `right: Unknown`); with the rule removed again, the pipeline test `a_soft_check_that_never_finishes_is_skipped_not_failed` failed on its new `UNKNOWN` assertion.
  - `cargo test -p koteli-core -p koteli-infrastructure -p koteli-application -p koteli-protocol`: 289 + 481 + 444 + 57 passed (plus integration binaries), 0 failed. Full gate: 12 steps passed.
  - Live, a scratch daemon on the stub copy with `[validation] cache = false` (one 120 s run per check) over a Cargo project with a test that sleeps 200 s: the task merged, and `task status` showed `Verification | UNKNOWN` and `Check Tests | skipped (did not finish within 120s (1 run); not a verdict on the change)`; the report said `merged: its change is committed (verification UNKNOWN)` and `Verification (by the system): UNKNOWN (skipped: Tests)`.
  - Not changed: the completion gate still asks below `VERIFIED`, as it did when this was `PARTIAL`.

#### T-159: I-033 S1 — design how the system derives STALE, CONFLICT, and UNKNOWN
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: a design section on the verification-model page: per state, the recorded facts that could decide it, the options, its order among the states, its readers and what changes for them, wire and persisted effects, unknowns, and a recommendation with the build slices it implies.
- **Acceptance passed** (2026-11-18): `check_markdown_links.py`, `check_docs.py`, and `check_agent_files.py` pass; each cited line was checked against the code (one corrected, `verification.rs:18` to `:19`). The user accepted the recommendation unchanged ("accept your recommendation").

### I-032 The system checks the acceptance criteria it can (closed 2026-11-18, feedback: "accept" after S1, closed on its exit criteria)

#### T-158: I-032 S4 — the independent review leaves system-checked criteria out
- **Status**: ✅ done | **Priority**: medium | **Area**: application
- **Desc**: `reviewer::checks_for` numbers only the criteria `koteli_core::criteria::parse` does not recognize, then the specialist checks; `reviewer::reviews` reviews an elevated-risk change only when it states such a prose criterion. A high-risk change is still reviewed on its specialist checks ([design](../docs/core/adaptive-orchestration.md#recommended-shape-option-b)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: the elevated-risk rule counting every criterion failed `an_elevated_risk_change_whose_criteria_the_system_checks_is_not_reviewed` (a `Review` check was recorded); the review listing every criterion failed `the_review_numbers_only_the_criteria_the_system_does_not_check` and `a_high_risk_change_whose_criteria_the_system_checks_is_reviewed_on_specialist_checks` (the question named the `test:` criterion).
  - `cargo test -p koteli-application --lib reviewer`: 21 passed, 0 failed. Full gate: 12 steps passed; the doc and agent-file checks rerun after the closing tracker edits also pass.
  - Not seen live (UNVERIFIED): the live-check stub edits only `.rs` and `.md` targets, so it cannot make an elevated-risk (CI or build file) change, and it logs no reviewer prompt; the acceptance asked for tests and the gate only.

#### T-157: I-032 S3 — the system checks `file:`, `no file:`, and `pub:` acceptance criteria
- **Status**: ✅ done | **Priority**: medium | **Area**: core/infrastructure/application
- **Desc**: `koteli_core::criteria` recognizes `file: <path>`, `no file: <path>`, and `pub: <file>::<item>`; `CommandValidationPipeline` decides them in the validated checkout (the path through `validate_workspace_path`, links refused), `pub:` through a `PublicItems` reader that `koteli-application` implements over `koteli-semantic` and the daemon wires in; they do not wait for `Tests`. The design's application wrapper is replaced by this injection so every outcome lands in one `Criteria` check ([design](../docs/core/adaptive-orchestration.md#recommended-shape-option-b)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: in `criteria`, a name match without the `::` boundary (failed the pub and test suffix tests), `no file:` treated as `file:`, `pub:` accepted on a non-Rust file, `pub:` ignoring the items, `no file:` left unparsed. In the pipeline: links followed (failed the link test), `file:` read from the project instead of the checkout (failed the met test: the change creates `src/new.rs`), the reader's items ignored, the path policy skipped (`../outside.rs` became unmet instead of unchecked). In `RustPublicItems`: the owning type dropped, test items kept, private items kept, each failed its test. The tool description without the `pub:` example failed its test.
  - `cargo test -p koteli-core -p koteli-infrastructure -p koteli-application`: 287 + 481 + 441 passed (plus integration binaries), 0 failed. Full gate: 12 steps passed (a first run failed at Clippy `type_complexity` on the form table, fixed with a `FormParser` alias).
  - Live, a scratch daemon on the same stub copy as T-156, over a Cargo project: `file: src/a.rs; no file: src/gone.rs; pub: src/a.rs::a` merged with `Check Criteria | passed (met: `file: src/a.rs`, `no file: src/gone.rs`, `pub: src/a.rs::a`)` and `VERIFIED` (so the daemon wires the item reader: without it `pub:` is skipped); `file: src/missing.rs; no file: Cargo.toml; pub: src/b.rs::nothere` ended `RetryExhausted` after 4 attempts, `FAILED`, with each unmet and its reason, and `src/b.rs` unchanged.
  - Found while testing: the semantic parser recovers from syntax errors, so a broken file declares no item (its `pub:` is unmet, not unchecked); `TypeCheck` rejects such a change anyway.
  - Not seen live (UNVERIFIED): a link or out-of-project path (covered by tests); `pub:` naming a method as `Type::method` (covered by the reader test).

#### T-156: I-032 S2 — the system checks `test:` acceptance criteria
- **Status**: ✅ done | **Priority**: medium | **Area**: core/infrastructure/application
- **Desc**: `koteli_core::criteria` recognises a `test: <name>` criterion and maps each checkable criterion's outcome to a soft `Criteria` check (any unmet fails, any unchecked skips, else passes); `CommandValidationPipeline` decides `test:` criteria after `Tests` passed from `cargo test --quiet -- --list` and `--list --ignored` in the same checkout and sandbox; the delegation report says what the system checked; the `run_coding_task` description names the form ([design](../docs/core/adaptive-orchestration.md#recommended-shape-option-b)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: each `criteria` rule broken in turn failed a core test — whitespace names accepted (`left: Some(Test("adds and subtracts"))`), a suffix not on a `::` boundary, ignored tests counted (`left: Met`), unchecked outranking unmet (`left: Skipped`, `right: Failed`), summary lines listed. In the pipeline: never adding `Criteria` failed 3 tests, an ignored list that never matches failed the ignored case, deciding without `Tests` passing failed the skipped case, the baseline dropping criteria failed its test. In the report: ignoring checkable criteria failed both report tests, dropping a passed `Criteria` message failed one; the tool description without the form failed its test.
  - `cargo test -p koteli-core -p koteli-infrastructure -p koteli-application`: 285 + 477 + 439 passed (plus integration binaries), 0 failed. Full gate: 12 steps passed (a first run failed at `cargo fmt --check` on the new tests, fixed).
  - Live, a scratch daemon on a copy of the live-check stub whose `.rs` marker is a `marked_tests::marked` test and whose criteria come from the prompt, over a Cargo project: `test: marked_tests::marked; the value stays 1` merged with `Check Criteria | passed (met: `test: marked_tests::marked`)` and `Verification | VERIFIED` in `task status`, and the report said "1 of 2 acceptance criteria were met, as the system checked (`Criteria`); the others were not checked by the system"; `test: marked_tests::absent` ended `RetryExhausted` after 4 attempts with `Check Criteria | failed (unmet: `test: marked_tests::absent` (no test is named `marked_tests::absent`))`, `Verification | FAILED`, and the file unchanged.
  - Not seen live (UNVERIFIED): the retry's worker prompt carrying the `Criteria` reason (the task error shows it as the validation failure the retry feedback is built from; the stub does not log prompts); the container path of the listing (no container configured; it shares `container_build` with the other checks); `Tests` failing with a `test:` criterion (unchecked, covered only by code reading).

#### T-155: I-032 S1 — design how koteli checks acceptance criteria itself
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: a design section on the adaptive-orchestration page: the evidence (criteria's form in `run_coding_task` and recorded runs; the checks validation already runs), the options (schema criterion kinds; recognising checkable free text; leave to the model), the mapping to result states, where checks run, unknowns, and a recommendation with the build slices it implies.
- **Acceptance passed** (2026-11-18): `check_markdown_links.py`, `check_docs.py`, and `check_agent_files.py` pass; each cited symbol and line was checked against the code. The user accepted the recommendation unchanged ("accept").

### I-031 The complexity score measures the design's missing factors (closed 2026-11-18, feedback: "accept the recommendation, start the first build slice" after S1, closed on its exit criteria)

#### T-154: I-031 S5 — a rejected attempt's lines changed and public-API break raise its retry's score
- **Status**: ✅ done | **Priority**: medium | **Area**: core/infrastructure/application
- **Desc**: on a rejected change the workflow driver hands each written file's content before and after to `RejectedChanges` (koteli-core); the plan log implements it, measuring lines added plus removed and the `Public` non-test items removed or re-signed, kept in memory per task, not in `Task`; the factory scores the retry with a `lines changed` factor (50, full at 400 lines) and a `public API break` factor that fills the public API weight to its full 125 ([design](../docs/operations/model-router.md#recommendation)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: both `lines_changed` tests against a stub returning 0 (`left: 0`); the design-example retry, public API break, and cap tests before the factors existed; `a_first_attempt_has_no_retry_factors` with `lines changed` forced on; the driver's rejection test with the hand-off call removed (`left: []`), and `an_accepted_change_hands_nothing_to_the_listener` with the driver reporting every change; both break tests in `retry_measure` against a stub returning 0 (`left: 0`, `right: 2` and `right: 5`). Six more breaks each failed a test: the factory ignoring the measure, a measure kept for an unplanned task, a measure not dropped with its record, a signature keeping body and value, private items counted, test items counted.
  - `cargo test -p koteli-core -p koteli-infrastructure -p koteli-application`: 276 + 472 + 436 passed (plus integration binaries), 0 failed. Full gate: 12 steps passed, GUI included (a first run failed at Clippy on a test's `clone`, fixed).
  - Live, a scratch daemon on a copy of the live-check stub that appends 250 lines, over a Cargo project whose one test always fails (the soft Tests check rejects, so the task retries): 4 attempts, each `rejected change measured for the retry … lines_changed=250 public_api_break=0` in the daemon log, and `task status` showed `Complexity | 0.12 fast: files 1 (+0.02), new work 1 (+0.05), coverage gap 1 (+0.01), lines changed 250 (+0.03)` on the retry's plan.
  - Not seen live: `public API break` (the stub only appends lines); covered by the `retry_measure` and factory tests.

#### T-153: I-031 S4 — the completion gate asks a human about a change scoring 0.80 or more below VERIFIED
- **Status**: ✅ done | **Priority**: medium | **Area**: core/infrastructure/application
- **Desc**: `completion_gate::needs_approval` also asks when the task's plan scores at least `HUMAN_REVIEW_SCORE` (0.80) and its checks assess below `VERIFIED`, returning what triggered it (`ApprovalNeed`); the workflow driver looks the score up through `TaskScores` (the plan log) and passes the need to the gate; the `merge_unverified` question and the `CompletionGate` result name the score ([design](../docs/operations/model-router.md#above-080)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: `a_change_scoring_0_80_or_more_below_verified_needs_approval` (`left: false`, `right: true`) and `the_need_names_the_risk_and_the_score_that_asked` (`left: None`) against a `needs_approval` that ignored the score. In the driver, never looking the score up failed `a_low_risk_change_scoring_0_80_below_verified_asks_and_names_its_score` (`left: 0`, `right: 1`) and `a_refused_high_scoring_change_says_its_score_and_is_not_committed`; moving the line to 0.70 failed `a_low_risk_change_scoring_below_0_80_is_not_asked_about`. Dropping the score from the question failed `a_high_scoring_change_is_asked_about_by_its_score_and_factors`; a `PlanLog` lookup returning `None` failed `the_gate_reads_the_score_of_a_tasks_latest_plan`. `VERIFIED` is never asked (table rows at 0.80 with passed checks).
  - `cargo test -p koteli-core -p koteli-infrastructure -p koteli-application`: 271 + 470 + 430 passed (plus integration binaries), 0 failed. Full gate: 12 steps passed, GUI included.
  - Not covered (UNVERIFIED): the gate asking live at 0.80 on a daemon. Without high risk, 0.80 needs the build factor, i.e. a `Cargo.toml` target the live-check stub cannot edit; a security directory in a scratch project reaches about 0.55. So the bootstrap line `.with_scores(behaviors.plans())` is shown by compilation and the `PlanLog` test, not by a running daemon.

#### T-152: I-031 S3 — the complexity score counts the targets no test covers
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application
- **Desc**: `CodeGraphService::untested_targets` counts the indexed Rust target files that define functions, hold no test code of their own, and none of whose functions test code calls by name (a directory target stands for its indexed files); `ComplexityInputs.untested` carries it into a `coverage gap` factor (75, full at 4 files) ([design](../docs/operations/model-router.md#measuring-the-missing-factors-design)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: `a_file_whose_functions_no_test_calls_is_untested` against a stub returning 0 (`left: 0`, `right: 1`). Each exclusion broken in turn failed both coverage tests: own test code ignored (`left: 3`, `right: 2`; `tests/it.rs` counted), calls from test code ignored (`left: 3`, `right: 2`), files with no function counted (`left: 4`, `right: 2`). `untested_targets_lift_the_design_example_to_balanced` and the cap test failed before the factor existed; `tested_targets_add_no_coverage_gap` failed with the factor forced on.
  - `cargo test -p koteli-core -p koteli-application`: 269 + 429 + 17 passed, 0 failed (one ignored). Full gate: 12 steps passed, GUI included.
  - Live, a scratch daemon on the live-check stub: `TARGETS: crates/core/src/repo.rs` (untested, used by another package) merged with `Complexity | 0.12 fast: files 1 (+0.02), dependents 1 (+0.01), new work 1 (+0.05), public API 1 (+0.02), coverage gap 1 (+0.01)`; `TARGETS: crates/core/src/tested.rs` (its own `#[cfg(test)]` module) merged with `0.07 fast: files 1 (+0.02), new work 1 (+0.05)`.
  - Not covered: name-matching precision on a real workspace (a common name any test calls counts as covered, by design).

#### T-151: I-031 S2 — the complexity score counts the public API at stake, with the rebalanced weights
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application
- **Desc**: `IndexView::dependents_of` (koteli-semantic) returns each (dependent, named) pair for many files in one pass over the index's uses; `CodeGraphService::other_package_dependents` uses it to count the indexed files outside a target's library package that name it (a directory target stands for its indexed files); `ComplexityInputs.public_api` carries it into a `public API` factor (125, full at 5 files), and the weights become files 175, dependents 150, coupling 100, security 125, persisted or build 75, areas 75, new work 50 ([design](../docs/operations/model-router.md#measuring-the-missing-factors-design)).
- **Acceptance passed** (2026-11-18):
  - Seen failing first: `only_files_of_another_package_count_as_public_api_dependents` against a stub returning 0 (`left: 0`, `right: 1`); with the package filter broken to count every dependent it failed `left: 3`, `right: 1`, and `a_target_no_other_package_names_has_no_public_api_dependents` failed `left: 1`, `right: 0` for `crates/app/src/cli.rs` (a binary's module); the same two breaks on the final one-pass code failed both again. Nine of the eleven `task_complexity` tests failed against the old weights; `dependents_of_many_files_are_each_files_dependents_in_one_pass` matches `file_dependents` file by file.
  - `cargo test -p koteli-core -p koteli-application`: 267 + 427 + 17 passed, 0 failed (one ignored); `cargo test -p koteli-semantic`: 49 passed. Full gate: 12 steps passed, GUI included.
  - Live, a scratch daemon on the live-check stub over a `koteli-core` library and an `app` binary (no root `Cargo.toml`): `ask "TARGETS: crates/core/src/repo.rs"` merged and `task status` showed `Complexity | 0.11 fast: files 1 (+0.02), dependents 1 (+0.01), new work 1 (+0.05), public API 1 (+0.02)`, again on the final binaries; `TARGETS: crates/app/src/main.rs` showed `0.07 fast: files 1 (+0.02), new work 1 (+0.05)`, no public API.
  - Not explained: that second task failed with "terminal stream with no output" after the plan and score; the stub log shows `worker writes []` (it found no `file: crates/app/src/main.rs` message). This change touches only scoring, not worker context, so it is taken as the stub's matching, but the cause was not traced.
  - Not covered: a real workspace's `.` target timing (the one-pass query bounds it to one scan of the index); a root package at `src/lib.rs` in a workspace counts a binary member's dependents as its own package.

#### T-150: I-031 S1 — design how the complexity score measures lines changed, an architecture decision, a public-API break, and a coverage gap
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: a design section on the model-router page: per missing factor, the evidence (what the factory knows before an attempt and what a rejected attempt's written files add), the options, rebalanced weights and their effect on tiers, the ≥0.8 human-review threshold, the unknowns, and a recommendation with the build slices it implies; the page's stale Limits line fixed.
- **Acceptance passed** (2026-11-18): `check_markdown_links.py`, `check_docs.py`, and `check_agent_files.py` pass; each cited symbol was checked against the code (a wrong type name, `AgentFactory`, corrected to `ApplicationBehaviorFactory`) and the worked examples recomputed with the scorer's integer rounding (one value corrected). The user accepted the recommendation unchanged ("accept the recommendation, start the first build slice").

### I-030 The TUI and GUI show a task's complexity score (closed 2026-11-18, feedback: "approve P33 and P34, start S2" after S1, closed on its exit criteria)

#### T-149: I-030 S2 — the GUI task detail shows the complexity score, its tier, and its factors
- **Status**: ✅ done | **Priority**: medium | **Area**: gui
- **Desc**: `koteli_gui::model::plan_rows` returns the detail's `Plan:` and `Complexity:` rows (`-` for a plan with no score), as `task status` draws them; `render_task_detail` shows one truncated row each inside the existing plan block, which is still drawn only when the task has a plan. The model-router page, the two gaps rows, and the changelog entry name the GUI too.
- **Acceptance passed** (2026-11-18):
  - Seen failing first: `plan_rows_show_the_complexity_score_its_tier_and_factors` against a stub returning only the plan row (`left: ["Plan: single (worker), 1 step: [src/lib.rs]; because: one writable target"]`). `cargo test -p koteli-gui`: 56 passed, 0 failed.
  - Not covered: the GUI seen live (UNVERIFIED). Under Xvfb, GPUI panicked with `failed to open window: Failed to create surface: PlatformNotSupported` (no DRI3 for Vulkan presentation); the user's own display was not used.

#### T-148: I-030 S1 — the TUI task detail shows the complexity score, its tier, and its factors
- **Status**: ✅ done | **Priority**: medium | **Area**: tui
- **Desc**: `draw_task_detail` gains a `Complexity:` line under `Plan:`, drawn by `TaskComplexity::line()` (as `koteli-cli task status` draws it), `-` when the task has no plan or no score; the info block's fixed line count grows from 6 to 7 so the checks and timing below it still fit. The model-router page and the two gaps rows say the TUI shows it.
- **Acceptance passed** (2026-11-17):
  - Seen failing first: `the_detail_shows_the_complexity_score_its_tier_and_factors` and the new `Complexity: -` assertion in `the_detail_shows_the_system_evidence` (both panicked at their `contains` asserts); with the line added but the count still 6, all three detail tests failed because the block cut its last line, which the count fix resolved. `cargo test -p koteli`: 730 passed, 0 failed, 2 ignored.
  - Live: a scratch daemon on the live-check stub merged `TARGETS: src/lib.rs`; `task status` showed `Complexity | 0.08 fast: files 1 (+0.03), new work 1 (+0.05)`, and the real `koteli` in a 120×40 pseudo-terminal (`/tasks`, Enter) showed `Complexity: 0.08 fast: files 1 (+0.03), new work 1 (+0.05)` under `Plan:`, with the checks and timing rows still in the block.
  - Not covered: a narrow terminal, where a long factor list is cut at the block's edge as the `Plan:` line already is (not seen live).

### Empty request parts no longer fail a provider call (override: the user's choice, 2026-11-17)

#### T-147: the provider adapters leave out empty texts and send an empty tool result as `(no output)`
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Desc**: the adapter audit after T-146 predicted three refusals; the user asked to fix them and to review the OpenAI-compatible adapter again for rare cases. OpenAI-compatible: an empty system prompt and an empty user message are left out, an empty text part beside images is dropped, an empty tool result is sent as `(no output)`, and blank tool-call arguments parse as `{}`. Anthropic: an empty or whitespace-only user text block is dropped, and a message left with no block is left out. Gemini: an empty user text part is dropped, and a content with no parts (an empty user message, a model turn with nothing to replay) is left out.
- **Acceptance passed** (2026-11-17):
  - Reproduced live on Kilo (`cohere/north-mini-code:free`, with your approval): an empty tool result got `400` "all elements in tool_results must have the 'outputs' property specified" (a placeholder passed); an empty user message got `400` "'text' field must not be empty".
  - Seen failing first: `empty_texts_are_left_out_and_an_empty_tool_result_says_so` (`left: ["system", "user", "assistant", "tool", "user", "user"]`), `blank_tool_arguments_are_an_empty_object`, `an_empty_user_text_is_left_out` (`left: 3, right: 2`), `empty_turns_and_empty_texts_are_left_out` (`left: 4, right: 2`); `non_empty_texts_and_tool_results_are_sent_as_they_are` pins that the rest is unchanged.
  - Live, through the real `OpenAiCompatibleBackend` (a throwaway ignored test, not committed): the refused conversation now answers, `LIVE OK: "The file a.txt appears to be empty or doesn't exist."`.
  - Not covered: Anthropic and Gemini live (their keys in `~/.koteli/.env` are empty), so their fixes rest on the offline tests and the providers' documented refusals (UNVERIFIED); blank tool arguments from a real provider (not seen).

### A reasoning-only answer no longer fails the next call on Cohere (override: the user's choice, 2026-11-17)

#### T-146: an assistant turn with no text and no tool calls is left out of an OpenAI-compatible request
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Desc**: the 2026-11-17 Kilo run failed 2 attempts with a provider `400`, both right after a push-back. A model that answered with reasoning only left an assistant turn with empty content and no tool calls; replayed, Cohere behind Kilo refused it: with its `reasoning_details`, "content items of type 'thinking' must be followed by content items of type 'text' for messages with empty 'tool_calls'", and without, "must have non-empty content or tool calls". `chat_request` now leaves such a turn out, as the Anthropic adapter already did.
- **Acceptance passed** (2026-11-17):
  - Reproduced live with direct requests to Kilo (`cohere/north-mini-code:free`, with your approval): a turn with tool calls and empty content passed in every variant; a turn with no tool calls and empty content failed with and without reasoning; the same turn left out passed.
  - Seen failing first: `an_assistant_turn_with_no_text_and_no_tool_calls_is_left_out` (`left: ["user", "assistant", "user"]`); `an_assistant_turn_with_text_keeps_its_reasoning_details` passes either way, pinning that a turn with text keeps its reasoning.
  - Live, through the real `OpenAiCompatibleBackend` (a throwaway ignored test, not committed): with the fix `LIVE OK: "helpers.py"`; with it reverted the original `400` verbatim.
  - Not covered: the Gemini adapter, which builds an empty `model` turn the same way (not observed failing).

### I-029 Superseded read results stop eating the token budget (closed 2026-11-17, feedback: "continue" after S2, closed on its exit criteria)

#### T-145: I-029 S3 — the read-chain design records the decision and what stays unknown
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: the design's decision line records the user's choice and what S2 built; new Unknowns say which pattern a real worker follows and whether stubs make it read again, both UNVERIFIED until a real run's `outline_lines_again` and ranges; I-027's past-the-cut unknown points to the ranges now recorded; Verified Behavior names the new tests. The gaps rows were updated by S2.
- **Acceptance passed** (2026-11-17): `check_markdown_links.py` and `check_docs.py` pass.

#### T-144: I-029 S2 — a superseded read result is sent as a stub; outlined reads keep their ranges
- **Status**: ✅ done | **Priority**: high | **Area**: core/agents/application
- **Desc**: the user accepted Option 2 and Option 6 (2026-11-17). Before a worker's turn is saved, each `read_file` result whose lines a later successful read of the same file returns is replaced by one line (`worker::superseded`, through a new defaulted `ToolLoopObserver::shorten_tool_results`); the benchmark's signals count the lines outlined reads asked for and of them the lines asked for again, and the scorecard lists each read's range.
- **Acceptance passed** (2026-11-17):
  - Seen failing first: `a_shortened_tool_result_is_saved_and_sent_as_shortened` without the hook's call (`left: [["search result"]]`); `a_read_a_later_read_covers_becomes_a_stub` against a stub that changes nothing; `a_read_nothing_later_covers_is_kept_whole` against coverage that is always true, and against a guard that lets a call id used twice be stubbed (`left: 2, right: 0`); `outline_lines_count_lines_asked_for_again_per_file` and the benchmark's signals against a count that never counts again.
  - Benchmark: *a large target read again and again is sent once* merged at 134,565 worker input tokens; with the hook's call removed it overflowed (`Context overflow: 32069 tokens, limit 32000`) after 8 reads and merged nothing. Its signals: `0/0/1/13/5200/4800/0`.
  - `gate.py`: `gate passed: 12 steps`; `cargo +stable clippy -p koteli-core -p koteli-agents -p koteli-application --all-targets -- -D warnings` (rustc 1.100.0) clean.
  - Not covered: a real model (the user closed live runs; a re-check is the user's call).

#### T-143: I-029 S1 — a long read chain's re-sent share measured, Option 2 recommended
- **Status**: ✅ done | **Priority**: high | **Area**: agents/docs
- **Desc**: measured 13-read chains of `factory.rs` at `6c44e97^` (the live run's worst scenario) through the real worker and a scripted model billing the prompt it was sent; wrote the numbers, four options, and a recommendation into the [design](../docs/agents/worker-agent.md#read-chains-and-re-sent-tool-results-design). The throwaway measurement is kept in the [plan](../.agents/plans/2026-11-17-read-chains.md).
- **Acceptance passed** (2026-11-17):
  - Re-sent tool results are 62–82% of the billed tokens; 13 disjoint 150-line pages bill 217,201 (the live run stopped at 218,947).
  - Option 2 saves 0% on disjoint or sliding pages and 39–70% when windows are read again (G 260,235 → 158,936; H 255,554 → 90,521; I 1,070,211 → 325,849).
  - Not covered: which pattern the live worker followed (the run counted reads, not ranges: UNVERIFIED).

### I-028 A paid task set 2 replay reads re-plans, staged work, push-backs, and outline reads (closed 2026-11-17, feedback: closed by the user after S3 and T-142, exit criterion unmet)

#### T-142: I-028 — a provider stream's burst no longer fails the model call
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure/docs
- **Desc**: override (a defect blocking the Initiative, the user's choice 2026-11-17): on the Kilo gateway 6 of 28 attempts failed with `chat stream consumer could not keep up`. `drive_sse_stream` parsed every event of one network read without yielding and each accumulator sent with `try_send`, so a gateway that flushed more than 64 events at once failed the call however fast the consumer drained. The accumulators now collect each event's deltas, and the reader awaits room for them.
- **Acceptance passed** (2026-11-17):
  - Seen failing first: `a_burst_larger_than_the_delta_channel_streams_every_delta` (`message: "chat stream consumer could not keep up"`); `a_burst_to_a_closed_receiver_is_still_read_to_the_end` against a forwarder that waits forever on a closed receiver (`Elapsed(())`).
  - Live, the same Kilo mini profile on the fixed build: 0 of 48 attempts failed on the stream, against 6 of 28 before; the run then hit Kilo's free-tier usage limit (16 × 429 `Free model usage limit reached`).
  - `cargo +stable clippy -p koteli-infrastructure --all-targets -- -D warnings` (rustc 1.100.0) clean; `gate.py`: `gate passed: 12 steps`.
  - Not covered: 2 × 400 `content items of type 'thinking' must be followed by content items of type 'text'` from the provider behind Kilo, a different defect, not investigated.

#### T-141: I-028 S3 — record the 2026-11-17 run and answer its four questions
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: record S2's run beside the 2026-11-14 one and answer what it can; the user chose this over a second paid run (2026-11-17, feedback at the checkpoint after S2 and S2b).
- **Acceptance passed** (2026-11-17): [recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2): S6 stays Future (12 coordinators, at most 2 steps, 0 re-planned); staged work across a retry stays deferred, UNVERIFIED (no sub-task passed); I-025's push-back held 3 of 3, too few for a rate; outlined targets read 39 times in 9 of 18 runs, finding a definition past the cut UNVERIFIED. Worker and workflow Unknowns updated.

#### T-140: I-028 S2b — benchmark runs keep their failed tasks' messages
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: S2's run kept only each failed attempt's class (17 `agent`, 7 `budget`, 34 `provider`) and two runs made no model call, with no message to say why. The harness's journal keeps every `TaskFailed` message; the live runner prints them grouped by message with counts, per run in the scorecard, the profile's key and task ids masked. Also checks whether the benchmark's 32,000-token default window caused S2's failures. Offline, no paid call; the user chose this before any re-run.
- **Acceptance passed** (2026-11-17):
  - The 32,000-token hypothesis is refuted: the benchmark's factory default is `Some(32_000)`, but `[default]` in `~/.koteli/agents.toml` sets `context-window = 200000`, and `agent_profiles` gives every profile `entry.context_window.or(default_context_window)`, so S2's `build` workers had 200,000. S2's messages are not recoverable: an attempt records only its class, and `agent` covers every non-outage failure of the agent or its model (`runtime/timing.rs`).
  - Seen failing first: `a_failure_line_masks_the_key_and_ids_and_stays_short`, `the_scorecard_groups_failures_by_message_most_first`, the scorecard's `failures` field, and `orchestration_benchmark` (a failed run kept no message).
  - Now the offline run lists, e.g., `high-risk, human denies: Task error: Validation failed: ["CompletionGate: high-risk change at PARTIAL not approved: the human declined"] (fatal: true)`; 24 benchmark tests pass.
  - `cargo +stable clippy -p koteli-application --all-targets -- -D warnings` (rustc 1.100.0) clean; `gate.py`: `gate passed: 12 steps`.
  - UNVERIFIED: the messages of S2's 17 `agent` failures and its two runs with no model call; the next paid run prints them.

#### T-139: I-028 S2 — a paid task set 2 replay on the `build` profile under a $1 cap
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: replay task set 2 (6 changes × 3 repeats) with `orchestration_benchmark_live` on the user's choice, profile `build`, cap $1.00, deadline 1800 s a delegation; keep the command, scorecard, signals, and `task stats` verbatim.
- **Acceptance passed** (2026-11-17): the run, verbatim.
  - Command: `KOTELI_BENCH_TASK_SET=2 KOTELI_BENCH_PROFILE=build KOTELI_BENCH_BUDGET_USD=1 KOTELI_BENCH_DEADLINE_SECS=1800 KOTELI_BENCH_OUT=<scratch>/i028-s2-scorecard.json cargo test -p koteli-application --lib orchestration_benchmark_live -- --ignored --nocapture`
  - Start line: ``live benchmark: profile `build` (mistral, ministral-3b-2512) · cap $1.000000 · 6 scenarios × 3 repeats · $0.055555 a task · prices 2026-11-13``; warm-up 45 s.

```text
| scenario | merged | modes | retries | re-plans | model calls | cost | signals p/e/o/r/s |
|---|---|---|---|---|---|---|---|
| split retry charged its children (2 files, 1 crate) | 0 of 3 | single | 0–0 | 0–0 | 0–26 | $0.000000–$0.016931 | 3/0/3/0/0 |
| split retry on one worker (3 files, 3 crates) | 0 of 3 | single | 0–0 | 0–0 | 5–13 | $0.003221–$0.009738 | 0/0/6/3/0 |
| route tasks by risk (3 files, 2 crates) | 0 of 3 | small-multi-agent | 0–0 | 0–0 | 13–19 | $0.005898–$0.010551 | 0/0/6/24/0 |
| audit refused command values (3 files, 2 crates) | 0 of 3 | single | 0–0 | 0–0 | 0–27 | $0.000000–$0.019987 | 0/0/6/6/0 |
| interrupted tasks keep timing (4 files, 1 crate) | 0 of 3 | single | 0–0 | 0–0 | 11–11 | $0.009237–$0.009932 | 0/0/3/6/0 |
| shared config may only tighten (7 files, 4 crates) | 0 of 3 | single, small-multi-agent | 0–0 | 0–0 | 3–12 | $0.001396–$0.014507 | 0/0/3/0/0 |

signals p/e/o/r/s: push-backs / attempts with no file written / targets shown as an outline / reads of them / sub-tasks run again after one staged a target: 3/0/27/39/0

task stats over every task the run made:
  Tasks: 70 (46 top-level, 24 sub-tasks); 12 Cancelled, 58 Failed
  Modes: 34 single, 12 small-multi-agent
  Attempts: 71 (1 tasks retried); failed by class: 17 agent, 7 budget, 34 provider; failed checks: 1 Lint
  Split tasks: 12 coordinators, 24 steps (most 2), 12 coupled steps (most 6 targets), 0 re-planned (counted from sub-tasks)
  Failed after a sub-task passed: 0 of 12 parents; passed sub-tasks cost $0.0000
  Time: queued 1416.8s, agent 7258.8s (human wait 0.0s), workflow 8.9s; checks: Lint 8.2s, TypeCheck 0.6s
  Cost: $0.1471

runs 18 of 18 · spent $0.147105 of $1.000000
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 422 filtered out; finished in 7252.11s
```

  - Read off (S3 draws the conclusions): 0 of 18 merged; provider 34 of 71 attempts (48%), agent 17, budget 7; 0 re-plans, 0 passed sub-tasks, 0 staged re-runs; 3 push-backs, none followed by a `files_written` failure; 39 reads of 27 outlined targets, in 9 of 18 runs. Two runs (*audit refused command values* 1, *split retry charged its children* 3) made no model call and ended in 9 s and 12 s; their cause is not in the output (UNVERIFIED).
  - S1's live columns, spreads, and signals total printed as designed on a real model.

#### T-138: I-028 S1 — the task set 2 runner reports push-backs, empty changes, outline reads, and re-run staged sub-tasks
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: the orchestration benchmark's runs count, per delegation, the push-backs the worker gave, the attempts that failed `files_written`, the targets preloaded as an outline and the `read_file` calls on them, and the sub-tasks that ran again after an earlier one staged the same target; the live runner's table, spreads, and scorecard show them. Offline, no paid call.
- **Acceptance passed** (2026-11-17):
  - Seen failing first: `a_sub_task_counts_as_run_again_when_an_earlier_one_staged_a_target_it_writes` (`left: 0, right: 2`) and `orchestration_benchmark` (*a large target…*: all signals 0); with the push-back matcher broken on purpose, scenario 14 failed with `push_backs: 0` against `1`.
  - Now: `| 13 | a large target is read by range and edited | merged | … | 0/0/1/1/0 |`, `| 14 | a worker that only describes its change is pushed back, then retried | merged | single | PARTIAL | 1 | … | 1/1/0/0/0 |`, `| 8 | a split rename … re-planned | … | 0/0/0/0/1 |`; 20 of 20 repeated runs pass.
  - Found: a coordinator's steps carry its own `created_at`, so sub-tasks are ordered by their UUIDv7 id; ordering by `created_at` miscounted 4 of 12 runs.
  - `cargo +stable clippy -p koteli-application --all-targets -- -D warnings` (rustc 1.100.0) clean; `gate.py`: `gate passed: 12 steps`.
  - UNVERIFIED: the live runner's new table columns and spreads on a real model (S2); the JSON scorecard fields are covered by its unit test.

### I-027 A large target's preload stops eating the token budget (closed 2026-11-17, feedback: closed by the user after S3)

#### T-137: I-027 S3 — an offline large-target scenario, before and after
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: a 13th `orchestration_benchmark` scenario, *a large target is read by range and edited*: a 165 KB generated target, a `Worker::ReadThenEdit` scripted worker (outline line or `grep_code`, then a 20-line `read_file`, then `edit_file`; shown the whole file, it edits at once), and a counter of the worker's billed input tokens that the test holds below the file whole.
- **Acceptance passed** (2026-11-17):
  - After: `merged | single | PARTIAL | 0 | 0 | 4/0/0 | $0.065577`; `the worker's calls billed 21519 input tokens; the file whole is 46320`.
  - Before (threshold raised so the file was preloaded whole, not committed): `failed: Agent error: Spawn failed: backend think error: Context overflow: 49648 tokens, limit 32000`; with the window raised to 1,000,000 as well, `merged … 2/0/0 | $0.297891` and `99122 input tokens`, and the new assertion failed. 78% fewer, inside S1's 62–92% preloaded share.
  - Found: the 16 KiB outline stops near the 470th of 1,500 definitions, so the worker had to grep for the one it edits (recorded under the design's unknowns).

#### T-136: I-027 S2 — a large target is preloaded as an outline
- **Status**: ✅ done | **Priority**: high | **Area**: agents/docs
- **Desc**: built the accepted [design](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design) in `worker::outline::preload`, called by `assemble_context`: a context file above 32 KiB is preloaded as its line count, size, and a numbered outline of its definitions (at most 16 KiB, then a cut line), or `read_file`'s default 200-line window when the outline has fewer than ten entries; smaller files stay whole. The 1 MiB and 4 MiB bounds still count the full size.
- **Acceptance passed** (2026-11-17):
  - Five `worker::outline` unit tests failed against an unimplemented stub, and `worker_context_preloads_a_large_target_as_an_outline_and_a_small_one_whole` failed against the old `assemble_context` (the big target was preloaded whole); all pass now, with the other 127 `koteli-agents` tests.
  - S1's measurement rerun on the built code: A 332,021 → 60,533 tokens, B 402,444 → 169,740, C 616,786 → 87,892, D unchanged (below the threshold); every change still merged.
  - `cargo +stable clippy -p koteli-agents --all-targets -- -D warnings` (rustc 1.100.0) clean; `gate.py`: `gate passed: 12 steps`.

#### T-135: I-027 S1 — design: a large target's preload stops eating the token budget
- **Status**: ✅ done | **Priority**: high | **Area**: agents/docs
- **Desc**: measured where an over-budget worker attempt's tokens go with the real worker on koteli's large files, and wrote the design in [worker agent](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design). No production code. Plan and measurement: [I-027 plan](../.agents/plans/2026-11-17-large-target-budget.md).
- **Acceptance passed** (2026-11-17): preloaded files were 62–92% of the billed tokens and re-sent tool results 4–25% across four scenarios (the table in the design); the user accepted Option 1 as recommended (32 KiB threshold, a first-200-lines fallback below ten outline entries).

### I-026 A split task an outage failed is resumed (closed 2026-11-14, feedback: closed by the user after S2)

#### T-134: I-026 S2 — a split task an outage failed is resumed, live
- **Status**: ✅ done | **Priority**: high | **Area**: docs/dev
- **Desc**: live check ([live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md)) on a scratch daemon built from master after #272, against a copy of the skill's stub model that answers the first 6 requests of the `src/b.rs` worker (one provider call's attempts, `MAX_ATTEMPTS`) with HTTP 429 and `Retry-After: 1`, and its gateway with no coupled group; `TARGETS: src/a.rs src/b.rs`. Corrects the stale comment in the live benchmark and the recorded run's present-tense line.
- **Acceptance passed** (2026-11-14):
  - `ask` exited 0 after 35.8 s. The first task split into `[src/a.rs] [src/b.rs]`; `src/a.rs` merged (staged), `src/b.rs` failed after the client's 5 retries (`LLM error: Provider error: stub - Some(429) - rate_limit`); progress read `the model provider was unavailable; resuming the task in 30s`. The resumed task merged both steps.
  - The chat's tool result, verbatim from the stub log, began `Coding task task-…c0ad merged: its change is committed (verification PARTIAL).` and `Resumed by the system after the model provider was unavailable once: task-…36f5 → task-…c0ad; the outcome above is the last attempt's.`, with `Sub-tasks: src/a.rs merged; src/b.rs merged` and both steps `Staged` passed.
  - Nothing of the failed attempt landed: the journal holds one `CommitAccepted`, by the resumed coordinator's agent, and each file ends with one marker, though the failed attempt's `src/a.rs` worker also wrote one. The daemon logged `delegated task failed on a provider outage; resuming it … wait_ms=30000` and `delegation resumed a coding task … plan=None`.
  - Not seen live: a split task whose step failed its checks is not resumed (S1's unit tests show it; a coordinator ends on its first failed step and cancels the rest, so both failing together is a race).
  - Daemon and stub stopped; the scratch `daemon.json` removed; `~/.koteli/daemon.json` never written.

#### T-133: I-026 S1 — a split task an outage failed is resumed
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: `run_coding_task` resumes a split task that a provider outage failed, with the same cooldowns, deadline, and report line as a single task, when every failed step failed on the provider; the resumed coordinator re-plans through `task retry`'s path. A split task whose step failed its checks is not resumed; a single task resumes as before. Correct the stale reason in the code comment and the [provider outages](../docs/agents/conversational-agent.md#provider-outages) section, and the Multi-provider routing gaps row.
- **Acceptance passed** (2026-11-14):
  - Seen failing first: `a_split_task_a_provider_outage_failed_is_resumed_and_lands_once`, on a real runtime that stages sub-tasks as `kotelid` does, with a model answering b's push-back once with a 429. Before the change its report read `Sub-tasks: src/a.rs merged; src/b.rs failed: LLM error: Provider error: inferx - Some(429) - rate_limit - all replicas at capacity` and `Sub-tasks' changes were staged in this task's work and discarded with it, so nothing was committed.`, and the task was not resumed. After it, the report names `Resumed by the system after the model provider was unavailable once: task-…`, both files hold the written content, and the journal holds one `CommitAccepted`.
  - Guards: `a_split_task_whose_merged_step_committed_is_not_resumed` (a merged step without the `Staged` check, as where nothing stages) seen failing first (4 submissions, not 1); `a_split_task_whose_step_failed_its_checks_is_not_resumed` passed before the change (nothing resumed a split task) and was seen failing against a deliberately broken check that ignored the other failed steps (4, not 1). The single-task outage tests pass unchanged.
  - The stale reason ("a split task's merged sub-tasks have landed", 2026-11-03, before I-012 S3) is corrected in the code comment and the [provider outages](../docs/agents/conversational-agent.md#provider-outages) section; Multi-provider routing gaps row and CHANGELOG updated.
  - Full gate passed (12 steps); Clippy on Rust 1.100.0 passed.


### I-025 An empty change is never reported merged (closed 2026-11-14, feedback: closed by the user after S3)

#### T-132: I-025 S3 — a prose-only worker's task is not reported merged, live
- **Status**: ✅ done | **Priority**: high | **Area**: docs/dev
- **Desc**: live check ([live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md)) on a scratch daemon built from master after #268, against a copy of the skill's stub model whose worker answers `src/prose.rs` only in prose, with no tool call, and writes any other target as before; one delegation of each, single targets. No code changed.
- **Acceptance passed** (2026-11-14):
  - `TARGETS: src/prose.rs`: `ask` exited 5 with `task task-… RetryExhausted`. The chat's tool result, verbatim from the stub log, began `error: Coding task task-… failed after its retries: Task error: Retry exhausted after 4 attempts: Task error: Validation failed: ["files_written: no file was written: the attempt answered without changing its targets (src/prose.rs); write the change to them with the file tools"] (fatal: false)` and read `Nothing was committed.`, `Verification (by the system): FAILED (failed: files_written)`, `Usage: 8 model turns, 0 tool calls, 120 tokens`. Each of the 4 attempts got the push-back (stub log: `You have not written any file. This task's result is the change written to its targets (src/prose.rs), not a description of it: …`; daemon log: `worker answered with no file written; pushing back once`, then `code worker done … changes=0`); attempts 2 to 4 saw the retry feedback; the daemon logged `task retry budget exhausted … attempts=4 retries=3`. `src/prose.rs` unchanged, no commit.
  - `TARGETS: src/written.rs`: `ask` exited 0 with `Merged`; the report read `Coding task task-… merged: its change is committed (verification PARTIAL).` and `Usage: 2 model turns, 1 tool call, 30 tokens` (no push-back); the file gained the stub's marker.
  - Daemon and stub stopped; the scratch `daemon.json` removed; `~/.koteli/daemon.json` never written.

#### T-131: I-025 S2 — an attempt that wrote no file is refused, after one push-back
- **Status**: ✅ done | **Priority**: high | **Area**: core/agents/infrastructure/docs
- **Desc**: build the [accepted design](../docs/core/workflow.md#an-attempt-that-wrote-no-file-design): the code worker pushes back once per attempt when the model answers with no file written; `TransactionalWorkflowDriver` fails a soft `files_written` check on an empty change that is not a coordinator's, before validation, so the task retries with feedback and ends `RetryExhausted`. A default-`mock` task now ends `RetryExhausted` instead of merging an empty change (accepted by the user 2026-11-14: mock is prototype test behavior).
- **Acceptance passed** (2026-11-14):
  - Seen failing first: the two worker push-back tests (no push-back happened), `a_worker_that_wrote_no_file_fails_files_written_softly_without_validating` (the empty change validated), and, with the workflow check switched off, `a_delegated_task_whose_worker_writes_no_file_is_not_reported_merged` and `a_split_task_does_not_merge_when_a_step_writes_no_file`, which then reproduced the defect verbatim: `Coding task … merged: its change is committed (verification PARTIAL).` With the check on, the split task's report reads `[src/a.rs] \`files_written\` failed (no file was written: …)`, `No sub-task merged, so nothing was committed.`, `Verification (by the system): FAILED (failed: files_written)`, and the tool result is `Err`.
  - Guarding as before: a coordinator's empty change commits; a writing worker merges (`a_delegated_task_runs_through_the_runtime_to_a_merge` on a test model that writes once pushed back). The code-prompt test was written with its change, not seen failing first.
  - Existing tests that merged on the offline model now use a writing model or accept `RetryExhausted`; 31 worker tests whose scripts end in prose get their push-back answered by a repeat of the last answer.
  - Full gate passed (12 steps); Clippy on Rust 1.100.0 passed.

#### T-130: I-025 S1 — design how a write task's empty change is handled
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: design only, in the [workflow](../docs/core/workflow.md#an-attempt-that-wrote-no-file-design): where a delegated task with write targets whose workers wrote no file is accepted today, with code citations; options; constraints; unknowns; a recommended build slice; the Commit proposal + merge gaps row.
- **Acceptance passed** (2026-11-14, the user: "both", name to the best fit): the design holds evidence with code citations (every task has write targets, the prompt invites prose, the loop ends on an answer without a tool call, the workflow commits an empty change, a sub-task's empty change is staged, the report says committed and `Ok`, only soft validation failures retry), four options, a recommendation (A, a soft `files_written` workflow check, and B, one worker push-back per attempt), a four-test build slice, constraints, three unknowns, and two decisions, both accepted; docs checks pass. No code.

### I-024 The orchestration benchmark runs against a real model (closed 2026-11-14, feedback: closed by the user after S3)

#### T-129: I-024 S3 — task set 2 replays koteli's past changes against a real model, and one run is recorded
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: the live benchmark's task set 2 (`KOTELI_BENCH_TASK_SET=2`) runs six past multi-file koteli changes, each on a fresh `git archive` checkout of its parent with the real code graph, `check_change`, staging, and typecheck-and-lint validation in a warm slot, against the `~/.koteli` profile under a dollar cap. Plan: [.agents/plans/2026-11-14-real-model-benchmark-task-set-2.md](../.agents/plans/2026-11-14-real-model-benchmark-task-set-2.md).
- **Acceptance passed** (2026-11-14):
  - 8 new unit tests (checkout of a parent tree, unknown commit, missing target, validation config, fixture shape, task-set choice) seen failing at `todo!()`, then passing; the offline benchmark unchanged and passing.
  - Recorded run on `build` (mistral, ministral-3b-2512), user cap $1.00: `runs 18 of 18 · spent $0.144222 of $1.000000`, `test result: ok. 1 passed`. Against S6: 14 of 18 plans were one coupled step (2 to 7 targets); splits had at most 2 steps (most 6 targets in a step); 0 re-planned. 51 of 64 attempts failed on Mistral 429s, so staged work is unread. Stated in [adaptive orchestration](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2). A first run, stopped after 2 rows ($0.025), printed no reports; reports were added and the run restarted.
  - Seen: an empty change (worker wrote prose, no file) committed and reported merged `PARTIAL`; recorded, not fixed (out of scope).

#### T-128: I-024 S2 — the orchestration benchmark's task set 1 runs against a real model
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: an ignored test, `orchestration_benchmark_live`, runs the offline scenarios with no planted defect through the benchmark harness on the model of a `~/.koteli` profile, under a required dollar cap split into per-task `budget-usd` shares. It prints a scorecard row per run and each scenario's spread, and refuses with the reason when there is no profile, key, price, or budget. Plan: [.agents/plans/2026-11-13-real-model-benchmark-runner.md](../.agents/plans/2026-11-13-real-model-benchmark-runner.md).
- **Acceptance passed** (2026-11-13):
  - 12 unit tests seen failing first at `todo!()`, then passing; the offline benchmark unchanged and passing.
  - Live refusal against `~/.koteli` before it had prices: `the live benchmark refused: no [prices.models."ministral-3b-2512"] in ~/.koteli/koteli.toml for profile `build`: without a price no budget can be enforced`.
  - The user priced the model at $0.04/$0.04 per million tokens and set a $0.10 cap. The first live run showed a harness defect: after a provider outage the delegation submits a fresh top-level task, and the harness read only one root (25 top-level tasks for 18 runs; rows summed $0.0038 against `task stats`' $0.0050). The harness now sums every root, counts outage resumes, and asserts each row's cost equals `task stats`'. The second run showed a wrong invariant: a split task whose steps all failed on an outage records no worker call, so the check is now run-wide.
  - Third live run on `build` (mistral, ministral-3b-2512): `runs 18 of 18 · spent $0.005040 of $0.085000`, `test result: ok. 1 passed`. Merged 14 of 18; 11 attempts failed on the provider; no key in any log. All three runs spent about $0.013.
  - Full gate passed; Clippy on Rust 1.100.0 passed for koteli-application.

#### T-127: I-024 S1 — design running the orchestration benchmark against a real model
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: in adaptive orchestration, with evidence from the code: which scenarios run against a real model and which parts stay scripted, how a run is started, how the profile and key are chosen without a secret reaching output, what a run records and where, its money and time bounds, and how nondeterminism is reported. Options with trade-offs and a recommendation; no code.
- **Acceptance passed** (2026-11-13, the user: "accept these"): the design holds evidence with code citations (the harness's scripted parts, where models are wired in, why expectations cannot hold with a real model, prices and budgets, ADR-0012, `TaskStats::from_tasks`, ignored live tests), what the run must answer for S6 and staged work, three start options and two task-set options, a recommended shape (A with task sets 1 and 2), constraints, four unknowns, and four decisions; docs checks pass. No code; the user accepted all four decisions.

### I-023 OCI isolation runs in a real container (closed 2026-11-13, feedback: closed by the user after S1)

#### T-126: I-023 S1 — a delegated task's shell, `check_change`, and validation run in a real Docker container
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure/docs
- **Desc**: with `[agent_shell] mode = "oci"` and `[validation] sandbox = "oci"`, delegate a task on a scratch daemon with a stub model and a local Rust image under rootful Docker 29.9.3; fix what breaks.
- **Acceptance passed** (2026-11-13):
  - Defect 1: the daemon refused to start: `` `cargo --version` in the image: … OCI runtime failed: invalid argument "type=bind,src=/tmp/.tmplTD3lu,dst=/workspace,rw" for "--mount" flag: invalid field 'rw' must be a key=value pair ``. Mounts now carry `ro` or nothing. Three tests (two in `process/oci.rs`, one in `validation.rs`) now require every `--mount` field to be `key=value`, `ro`, or `readonly`, and were seen failing first.
  - Defect 2: the chat's `bash` ran as uid 0 with no capabilities: `mkdir: cannot create directory 'made': Permission denied`. Every container now runs as its workspace's owner (`--user <uid>:<gid>`, `--userns=keep-id` for Podman). `a_shell_container_runs_as_the_owner_of_its_workspace` (a recording fake runtime for Docker and Podman) was seen failing first.
  - Live after both fixes: the chat's `bash` printed uid `1000`, `ROOT_READONLY`, interfaces `lo` only, `NET_BLOCKED`; `made/by/bash/f` reached the project owned by the user. The worker's `check_change` answered "The project builds with your changes (cargo check, 1.0 s)". The report read `Checks (run by the system): UTF-8 passed, TypeCheck passed, Lint passed, SourcePolicy passed, Tests passed, Semantic passed`, `VERIFIED`, `Merged`. `docker events` showed a `koteli-<uuid>` container for each of them, and `docker ps -a` listed none left. A crate depending on `cfg-if` passed all checks the same way, with the dependency fetched into the slot's `cargo-home`.
  - The official `rust:1.99` image has no clippy (the daemon would refuse it); the check used a local image built from it with `rustup component add clippy`.
  - Full gate passed (12 steps); Clippy on Rust 1.100.0 passed for koteli-infrastructure.

### I-022 `config show` names each setting's source (closed 2026-11-13, feedback: closed by the user after S1)

#### T-125: I-022 S1 — `config show` names each setting's source
- **Status**: ✅ done | **Priority**: high | **Area**: application/cli/docs
- **Desc**: `koteli_application::daemon::load_layered_daemon_file` reads the home, shared project, and personal project `koteli.toml` files level by level. It returns the merged config with `allow_destructive` resolved as the TUI resolves it, the files looked for, each key's level, and the settings nothing applies from their file. `koteli-cli config show` prints the files, a Source column, and "Set but not applied". JSON keeps `found`, `path`, and `config`, and adds `files`, `sources`, and `ignored`.
- **Acceptance passed** (2026-11-13):
  - Unit tests: seven in `crates/application/src/daemon/config_sources.rs`, covering a source per key, a project's daemon key not applied, a shared relaxation ignored with the home value applied or none, the shared file tightening, the personal file winning and holding `allow_destructive` only, a broken or unknown setting still an error, and no files. Five of them were seen failing against a version that skipped the shared and personal files and the home `allow_destructive`. Two CLI tests (text rows and reasons; JSON keeps `path` and `config` and adds the new fields) were seen failing against a renderer that dropped the source column, the ignored section, and the new JSON fields.
  - Live, with the real `koteli-cli` in a scratch HOME and git project (home `llm_provider = "openai"`; shared `allow_destructive = true` and `workers = 4`), `config show` listed the three files with `local … (not found)`, the rows `workers | 4 | project` and `llm_provider | openai | home`, and under "Set but not applied" `allow_destructive in project: a shared project file may not skip confirmations; …` and `workers in project: the daemon reads its settings from ~/.koteli/koteli.toml only`.
  - With `allow_destructive = true` in `koteli.local.toml` it added `allow_destructive | true | local`, and `--output json` carried `"allow_destructive": true` in `config`, the three `files`, `sources`, and both `ignored` entries with `shared_file_may_not_relax` and `daemon_reads_home_only`.
  - A broken personal file exited 2, naming the file.
  - Full gate passed (12 steps); Clippy on Rust 1.100.0 passed.

### I-021 A task's plan survives a daemon restart (closed 2026-11-13, feedback: closed by the user after S1)

#### T-124: I-021 S1 — a task's plan is saved in its task record
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/docs
- **Desc**: the runtime saves each task's latest compiled plan in its `TaskRecord` (an optional `plan` field in version 1 records, approved 2026-11-13) and `kotelid` gives a restored task its plan back, so `get_task`/`list_tasks`, `task status`, and `task stats` show and count it after a restart.
- **Acceptance passed** (2026-11-13): `TaskRecord` gained an optional `plan` (`StoredPlan`, `StoredComplexity`), omitted when absent; `PlanKeepingStore` attaches the plan as the runtime saves a record; bootstrap restores kept plans into the `PlanLog` (`restore`, `shown`), and `TaskService` shows them. Tests: core round trip, no `plan` field without one (seen failing with `skip_serializing_if` removed), the pinned v1 fixture still decodes with no plan, a pinned v1 fixture with a plan, an unknown plan field refused; the store wrapper saves the compiled plan and keeps a restored one (seen failing with the wrapper passing records through and `shown` ignoring restored plans); a bootstrap restart shows a record's plan and re-saves the interrupted task as failed with it (seen failing with the restore skipped). Live on a scratch daemon with the stub model: `ask "TARGETS: src/a.rs src/b.rs src/c.rs"` merged; before and after a `kotelid` restart `task status` printed `small-multi-agent (coordinator), 3 steps: [src/a.rs] [src/b.rs] [src/c.rs]` and `0.14 fast: files 3 (+0.09), new work 1 (+0.05)`, and `task stats` printed `Modes: 1 small-multi-agent` and `Split tasks: 1 coordinators, 3 steps (most 3), …` with no `plan not kept`; the record file held `"plan"`.

### I-020 Refusals in a client's workspace reach the audit trail (closed 2026-11-13, feedback: closed by the user after S1)

#### T-123: I-020 S1 — `workspace.*` file-tool refusals are recorded
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: `WorkspaceService::with_audit(bus)`, wired with the daemon's event bus in `bootstrap.rs`: each workspace opened for a task gives its `CapabilityEnforcer` and its file tools (`code_repository_tools_recorded`) a `DecisionRecorder` for the task and agent, so out-of-scope writes (`capability`) and non-project paths (`project_path`) are recorded as an in-process worker's are. The security model's lists and the Audit trail gaps row corrected: task workers already recorded; the workspace RPC did not.
- **Acceptance passed** (2026-11-13): two tests in `crates/application/src/workspace.rs`: a refused `write_file` outside `src/` and a `read_file("../secret")` give `capability` and `project_path` denials with the task and agent (seen failing with `with_audit` a no-op: `left: []`), and an allowed write and commit record nothing (seen failing against a version that records every call). Live on a scratch daemon and home with the stub model: after a delegated task merged, a raw TCP client authenticated, opened a workspace on it, and got `path 'Cargo.toml' is not in the writable scope of this task`, `path traversal is not allowed`, and a successful read; `koteli-cli audit` then listed `denied capability by policy: write Cargo.toml` and `denied project_path by policy: read ../secret`, each with the task and agent, and nothing for the read.

### I-019 Validation runs in the container when chosen (closed 2026-11-13, feedback: confirm recommendation after S1, closed by the user)

#### T-122: I-019 S3 — `check_change` builds in the container when chosen
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure/docs
- **Desc**: under `[validation] sandbox = "oci"` a worker is offered `check_change` again; it fetches dependencies on the host into the slot and runs `cargo check --message-format=short` through the same container path as validation. A dependency it cannot fetch is its answer (a failure); a runtime failure answers "no verdict" (skipped), and validation still checks the change. `run_in_container` returns a container failure as a value (`ContainerFailure`) instead of a message, so validation maps it to a hard failure and the change check to no verdict without reading text.
- **Acceptance passed** (2026-11-13): three change-check tests against the fake runtime (it builds in the container after a host fetch and returns the runtime's `error[E0308]` diagnostics, nothing built on the host; exit 125 gives no verdict; an unfetchable dependency fails and starts no container), each seen failing against a deliberately broken version (S2's refusal restored fails all three; a runtime failure mapped to a hard failure fails the no-verdict test; a skipped fetch fails the build and fetch tests); the S2 container tests still pass with `checks_changes()` now true.
  Live on a scratch daemon with the logging fake `podman` and a stub copy that calls `check_change` when offered: the worker was offered it (`worker offered check_change: True`), called `write_file` then `check_change`, and got "The project builds with your changes (cargo check, 0.0 s)"; the fake runtime logged that check as `cargo check --quiet --message-format=short` with `--network none ... --pull never --user 1000:1000 --userns=keep-id` and the slot's three mounts, then validation's three checks; the task merged VERIFIED. Full gate passed (12 steps); Clippy on Rust 1.100.0 passed. UNVERIFIED: any check inside a real container (no Docker or Podman on this host).

#### T-121: I-019 S2 — validation checks run in the container when chosen
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure/application/docs
- **Desc**: `[validation] sandbox = "oci"` (default `"host"`) per the accepted [design](../docs/core/security-model.md#validation-in-a-container-design): the daemon refuses to start without `[agent_sandbox]`, with `cache = false`, with an unusable runtime or image, or an image without cargo and clippy; each validation fetches dependencies on the host into the slot's own `CARGO_HOME` from outside the checkout, then runs `TypeCheck`, `Lint`, and `Tests` through the OCI runner with no network, the checkout, target, and read-only cargo home mounted, and no host variables; a runtime failure fails the check hard with no host fallback. `check_change` is not offered under `"oci"` until S3.
- **Acceptance passed** (2026-11-13): seven validation tests against a fake runtime executable that records its arguments (every cargo check runs through it with no network, `--pull never`, the three mounts, the slot owner's user, and only the four build variables, after a host fetch, with nothing built on the host; a runtime failure fails `TypeCheck`, `Lint`, and `Tests` hard; an unfetchable dependency fails `TypeCheck` and starts no container; the fetch ignores a malformed `.cargo/config.toml` the change wrote; no slot fails closed; `check_change` builds nothing; the start-up probe asks the image for cargo and clippy and refuses on exit 127), three runner tests (build mounts and `--pull never` before the image, Podman `--userns=keep-id`, a comma or relative mount refused), and a config test (`"oci"` refused without `[agent_sandbox]` or with `cache = false`, an unknown value refused), each seen failing against a deliberately broken version.
  Live on a scratch daemon and home: with no runtime installed it refused to start (`failed to set up container validation: validation.sandbox = "oci": OCI sandbox runtime is unavailable: expected podman`, exit 1), and without `[agent_sandbox]` (`daemon config is invalid: validation.sandbox = "oci" requires [agent_sandbox] with a local image`). With a logging fake `podman` on `PATH` and the stub model, `ask --yes "TARGETS: src/lib.rs"` merged; the fake runtime logged `image inspect`, the two probes, then `cargo check --quiet`, `cargo clippy --quiet --no-deps -- -D warnings`, and `cargo test --quiet`, each with `--network none --read-only ... --pull never --user 1000:1000 --userns=keep-id`, the slot's checkout (rw), target (rw), and cargo-home (ro), and the four variables; the slot's checkout held the host fetch's `Cargo.lock` and its target only `tmp`. Full gate passed (12 steps); Clippy on Rust 1.100.0 passed. UNVERIFIED: any check inside a real container (no Docker or Podman on this host), so the user mapping, PID limit, toolchain pins, and start-up cost stay the design's unknowns.

#### T-120: I-019 S1 — design validation in a container
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: design only, in the [security model](../docs/core/security-model.md#validation-in-a-container-design): where validation's cargo checks and `check_change` start host processes, what the OCI runner isolates, options for the setting and for dependencies with no network, a recommended shape and first build slice with observable acceptance, constraints, unknowns, and decisions; the page's `oci` claims corrected to say it isolates `bash` only; the Container sandbox and Sandbox (container) gaps rows.
- **Acceptance passed** (2026-11-13, the user: "confirm recommendation"): the design holds evidence with code citations and a measurement (2026-11-13, cargo 1.99.1: `cargo fetch` inside a project followed a planted `.cargo/config.toml` source replacement, while from another directory with `--manifest-path` it ignored it and fetched `cfg-if v1.0.5`; `cargo build --offline` against that `CARGO_HOME` succeeded writable and read-only), three setting options and four dependency options, a recommended shape (A and 1), a first build slice with observable acceptance, constraints, four unknowns, and four decisions to accept; docs checks pass. No code; the user accepted all four decisions.

### I-018 Task workers follow the project's AGENTS.md (closed 2026-11-13, feedback: next after S1, closed by the user)

#### T-119: I-018 S2 — the independent reviewer receives the project's `AGENTS.md`
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: `ReviewingPipeline::with_project_instructions` sends the reviewer the task repository's `AGENTS.md` after the change it reviews, through the shared loader, read for each review; the daemon turns it on for an on-disk task repository. Verdicts and the system prompt are unchanged.
- **Acceptance passed** (2026-11-13): a reviewer test, seen failing first against a no-op builder (`left: 1, right: 2` messages), shows the guidance after `change_review`, untrusted, and read again for the next review; a second shows a project without the file sends only the change.
  Live on a scratch daemon and home against the stub model: `ask --yes "TARGETS: src/auth/session.rs"` (high risk, so reviewed) merged with `Review` passed, and the stub logged `review request: 3 messages, guidance at [2]: 'Write in British English.\n'` (system, change, guidance); after `AGENTS.md` was removed, the same delegation merged with `review request: 2 messages, guidance at []`. Full gate passed (12 steps); Clippy on Rust 1.100.0 passed.

#### T-118: I-018 S1 — code workers receive the project's `AGENTS.md`
- **Status**: ✅ done | **Priority**: high | **Area**: agents/application/docs
- **Desc**: one loader (`crates/application/src/project_instructions.rs`) for chat turns and workers; `CodeWorkerInput::with_project_instructions` sends the guidance after the task on every model call, outside the conversation a checkpoint saves; on a fresh attempt it counts toward the 4 MiB context total after the files, replaced by a note when they fill it; `ApplicationBehaviorFactory::with_project_instructions` reads the file for every attempt, and the daemon turns it on for an on-disk task repository. Not built: the independent reviewer (S2).
- **Acceptance passed** (2026-11-13): three worker tests (guidance after the task on every call and absent from the checkpoint; a resumed worker gets the guidance it is given now; a note replaces guidance the files leave no room for) and two factory tests (a worker receives the file, re-read for the next attempt; none without it), each seen failing first against a no-op builder; the moved loader keeps its five tests.
  Live on a scratch daemon and home against the stub model: `ask --yes "TARGETS: docs/a.md"` merged, and the stub logged the worker's first request as `4 messages, guidance at [2]: 'Write in British English.\n'` (system prompt, task, guidance); after `AGENTS.md` was removed, the same delegation merged with `3 messages, guidance at []`. Full gate passed (12 steps); Clippy on Rust 1.100.0 passed. UNVERIFIED: a resumed attempt live (unit-tested only), and a coordinator's children live (the stub groups two targets into one step).

### I-017 Recovery of commits staged outside the project root (closed 2026-11-13, feedback: approved after S1, closed by the user)

#### T-117: I-017 S3 — a daemon chat undo commits through the project's store
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: `UndoStore::undo_with_base` takes the pins, store, and staging root an undo commits through; the daemon passes the project's runtime store and the project root, so an undo leaves no `.koteli/store` in the project and stages where start-up recovery looks. `UndoStore::undo` (no daemon) keeps a store beside the files.
- **Acceptance passed** (2026-11-13): the daemon undo test, seen failing first ("the undo left a store in the project"), asserts no `.koteli` in the project and the commit in the project's runtime `commits.jsonl`; the pinned undo test of a `sub/` turn asserts no `.koteli` under the project or `sub/`.
  Live on a scratch daemon and home against a stub model: a turn from `sub/` wrote `sub/note.md`; `chat_agent.undo` sent to `kotelid` over its TCP protocol answered `reverted: ["note.md"]`, the project runtime store's `commits.jsonl` went from 1 to 2 lines, `git status` was clean, and no `.koteli` existed in the project.

#### T-116: I-017 S2 — chat turns stage at the project root
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure/application/docs
- **Desc**: build option A of the [design](../docs/core/repository-model.md#commits-staged-outside-the-project-root-design), whose four decisions the user accepted 2026-11-13: `FilesystemRepository::with_staging_root` stages commits and rollbacks under a directory holding the root, with manifest paths relative to it, and refuses a root outside it, on another filesystem (Unix), or with residue at either place; the daemon opens every chat turn with the project root as staging root and the project's store; start-up recovery also runs at the project root when `repo_path` names another directory. Not built: chat undo (S3).
- **Acceptance passed** (2026-11-13): unit tests, each seen failing against a stub that ignored the staging root, stop a `sub/` commit at every step before it is recorded and recover it at the project root byte for byte, keep it when stopped after, and show a commit and rollback leave no `sub/.koteli`; residue an older build left in `sub/` still refuses; a daemon test, seen failing on the old turn setup, shows a turn from `sub/` makes no store for `sub/` and is refused by residue at the project root.
  Live on a scratch daemon and home against a stub model: a turn from `sub/` wrote `sub/note.md`, after which `git status` listed only `?? sub/note.md`, no `.koteli` existed in the project, and the runtime held one project key; a planted crash after the first install of a `sub/a.txt` modify, under the root's transaction directory, was undone at the next start (`undid a commit a crash interrupted … restored=["sub/a.txt"]`), and a turn from `sub/` then ran; residue under `sub/.koteli/store/transactions` still refused a turn from `sub/` by path. UNVERIFIED: the other-filesystem refusal (no second filesystem inside a scratch project), and Windows.

#### T-115: I-017 S1 — design recovery for commits staged outside the project root
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: design only, in the [repository model](../docs/core/repository-model.md): every daemon caller that commits under a root other than the project root (chat turns rooted in a subdirectory, chat undo) with the store each uses and what start-up recovery reads; options; constraints; unknowns; a recommended build slice with observable acceptance; the Rollback and Tree store gaps rows.
- **Acceptance passed** (2026-11-13): the [design](../docs/core/repository-model.md#commits-staged-outside-the-project-root-design) holds the evidence with code citations and a live run (a scratch daemon started past residue under `sub/`; a turn from `sub/` refused with `InterruptedTransaction` while one from the root answered; `git status` listed the residue), four options, a recommended shape (A: every daemon repository stages at the project root and records in the project's store; manifest version 1 unchanged), a first build slice with observable acceptance, constraints, unknowns, and four decisions to accept. No code.

### I-016 State outside the repository (closed 2026-11-13, feedback: closed by the user)

#### T-114: I-016 S7 — a shared `.koteli/koteli.toml` may only tighten
- **Status**: ✅ done | **Priority**: high | **Area**: shared/infrastructure/application/tui/docs
- **Desc**: the TUI resolves `allow_destructive` from `~/.koteli/koteli.toml`, the shared `.koteli/koteli.toml` (false applies, true is ignored with a notice when a chat starts), and the personal `.koteli/koteli.local.toml`; "allow for this directory" writes the personal file; `/init` writes `.koteli/.gitignore` (`koteli.local.toml`, `store/`). Not built: `koteli-cli config show` naming each key's source (an output change, left open).
- **Acceptance passed** (2026-11-13): a table-driven test over eight combinations of the three levels checks the value and the notice; tests write the approval to the personal file without touching the shared one, refuse a broken personal file, and find the `.gitignore` from `/init`; six mutations each fail a test.
  Seen in the TUI through a pseudo-terminal: a project whose shared file set `allow_destructive = true` showed "Ignored allow_destructive = true in …/.koteli/koteli.toml"; `/init` in a fresh project wrote `.koteli/.gitignore`, and `git status` there listed `.koteli/koteli.toml`, `.koteli/.gitignore`, `AGENTS.md`, and `.agentignore`, not `koteli.local.toml` or staging residue.

#### T-113: I-016 S6 — design a committed `.koteli/` with a trust step
- **Status**: ✅ done | **Priority**: medium | **Area**: docs
- **Desc**: design only: which keys a project file may set, the trust step, the personal override file, what stays ignored; the build needs its own approval (security boundary).
- **Acceptance passed** (2026-11-12): the [design](../docs/architecture/configuration.md#committed-project-configuration-design) holds the evidence with code citations (including that "allow for this directory" writes `allow_destructive = true` into the shared project file), how Claude Code and Codex gate project config, four options, a recommended shape (B: a committed file may only tighten; personal choices in `koteli.local.toml`; `/init` writes `.koteli/.gitignore`), constraints, unknowns, and three decisions for the user. No code.

#### T-112: I-016 S5 — an instruction file that `/init` writes and a turn loads
- **Status**: ✅ done | **Priority**: medium | **Area**: application/infrastructure/docs
- **Desc**: `daemon::chat::instructions` reads the project root's `AGENTS.md` (link-refusing resolver, 32 KiB, cut at a character with a size note) into an untrusted message; `GuidedChatBackend` sends it first on every model call without adding it to the conversation; `/init` writes `PROJECT_INSTRUCTIONS_TEMPLATE` when no `AGENTS.md` exists.
- **Acceptance passed** (2026-11-12): unit tests cover a present, missing, empty, oversized (a character straddling the limit), and linked file, and the backend sending the guidance first on the plain and the streaming path; a turn test finds the guidance first in every model request and absent from the published transcript; six mutations each fail a test. `/init` writes the template and keeps an existing file.
  Seen live: a scratch daemon on a recording stub model, in a project whose `AGENTS.md` held a marker; every request's second message (after the system prompt) was `{"koteli_untrusted_data":{"content":"# AGENTS.md … kiwi-7731 …","source":"project_instructions:AGENTS.md"}}` and the third the user's prompt. The stub answers plain prompts with nothing usable, so that turn ended in provider retries; the transcript side is covered by the turn test only.

#### T-111: I-016 S4 — `/init` writes only what a project can set
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure/tui/docs
- **Desc**: `generate_project_config_template` writes `PROJECT_CONFIG_TEMPLATE` (only `allow_destructive`, commented out) and the root `.agentignore`, each only when missing, and no `agents.toml` or prompts directory; the user level keeps its full templates.
- **Acceptance passed** (2026-11-12): an infrastructure test lists `.koteli` holding only `koteli.toml` with the template's text, and keeps an existing project file; a TUI test uncomments the template and finds exactly the keys `ChatCfg` reads; both fail when `/init` writes the user-level templates again. The user template test is unchanged and passes.
  Seen in the TUI: run in a pseudo-terminal on a scratch project and scratch home, `/init` left the project holding `a.txt`, `.agentignore`, and `.koteli/koteli.toml` with the project template, and no `agents.toml` or `prompts/`.

#### T-110: I-016 S3 — the endpoint record moves out of the repository
- **Status**: ✅ done | **Priority**: high | **Area**: shared/client/kotelid/docs
- **Desc**: `kotelid` writes its endpoint record to `~/.koteli/runtime/<project-hash>/daemon.json` (through `ResolvedDaemonConfig::project_state_dir`, so the binary stays off the infrastructure crate) and no file in the project; `DaemonDiscovery` reads the runtime records and keeps those whose project root holds the start directory, nearest first, links resolved; the project `.koteli/daemon.json` is read for one release, after them. Built by matching the record's project root instead of hashing in the client, which would have given `koteli-client` a hashing dependency.
- **Acceptance passed** (2026-11-12): discovery tests order the nearest served root first, never take another project's record, match through a symlinked start directory, and report a malformed record without hiding a live one; five mutations of the new discovery code each fail a test; the daemon's endpoint tests write and clean up the record in the state directory.
  Seen live: two scratch daemons for projects `a` and `b` (b started last, so `~/.koteli/daemon.json` named it); `koteli-cli status` from `a`, `a/sub`, and `b` each reached its own project's daemon, and from `c`, holding a `.koteli/daemon.json` copied from `a`'s record, reached `a`; neither project gained a file (`b/.koteli` kept only `koteli.toml`); after SIGTERM both runtime records and the user record were gone.

#### T-109: I-016 S2 — the store and the web cache move out of the repository
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure/application/docs
- **Desc**: `FilesystemRepository::try_create_with_store` keeps blobs, trees, snapshots, and `commits.jsonl` in a directory its caller chooses; `StateRoot` gives the daemon `~/.koteli/runtime/<hash of the root>/store/` and a runtime without a home a temporary directory; the web cache is `runtime/<project-hash>/web-cache/`; a commit, rollback, or snapshot apply removes the `.koteli` directories its staging leaves empty; recovery reads the store's `commits.jsonl`, then the old one; [migration guide](../docs/migrations/2026-11-state-outside-repository.md).
- **Acceptance passed** (2026-11-12): repository tests keep objects in the given directory and leave no `.koteli` after a commit, a failed install, and a rollback, keep a project's `koteli.toml`, leave a store beside the files where it is, and recover an interrupted commit with the store outside and one the old layout recorded; a bootstrap test runs a task with an execution home and finds only the project's files. Each was seen failing: four mutations of the new code and the old constructor in bootstrap (`[".koteli", "notes"]`).
  Seen live on a scratch project and scratch home: a delegated edit of `notes.md` merged and the project held only `.git` and `notes.md`, with `blobs`, `trees`, and `commits.jsonl` under the home's `runtime/<hash>/store`; a turn that changed no file left the project as it was; `koteli-cli chat` left its directory as it was and removed its temporary directory at exit. Not run live: a web fetch (no network in the check), so the cache's new place is covered by unit tests only.

#### T-108: I-016 S1 — design state outside the repository
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: in the configuration page, design where koteli keeps state and what a repository's `.koteli/` holds: today's behaviour with code citations and the live run, what other harnesses do, options, the recommended shape per slice, constraints, unknowns, decisions.
- **Acceptance passed** (2026-11-12): the [design](../docs/architecture/configuration.md#state-outside-the-repository-design) holds the evidence with code citations, the comparison of five harnesses, four options, the recommended shape for S2 to S6, constraints, unknowns, and the accepted decisions.
  Seen live: on a scratch project and scratch home, one `koteli-cli ask --yes "say hello"` turn created `.koteli/store/trees` and `.koteli/store/blobs` in a project that never ran `/init`; `koteli-cli chat` did the same in a second directory.

### I-015 Statistics over recorded tasks (closed 2026-11-11, feedback: closed by the user)

#### T-107: I-015 S2 — `koteli-cli task stats`
- **Status**: ✅ done | **Priority**: high | **Area**: protocol/cli/docs
- **Desc**: `koteli_protocol::TaskStats::from_tasks` and `lines()` compute statistics over `task.list`; `koteli-cli task stats` prints them as text or JSON, `No tasks.` when empty.
- **Acceptance passed** (2026-11-11): unit tests over a fixture with a single-file task, a split task with a coupled step, a re-planned split task, a parent that failed after a sub-task merged, and a task rejected once then committed assert each count and line; the CLI test covers text, JSON, empty, and an unavailable daemon; each was seen failing against a deliberately broken implementation.
  Seen live: a scratch daemon ran `TARGETS: src/a.rs` and `TARGETS: src/a.rs src/b.rs src/c.rs`; `task stats` printed `Tasks: 5 (2 top-level, 3 sub-tasks); 5 Merged`, `Modes: 1 single, 1 small-multi-agent`, and `Split tasks: 1 coordinators, 3 steps (most 3), …`. After a daemon restart it printed `Modes: 2 plan not kept (from before a daemon restart)` and no split tasks: the split numbers cover only tasks since the last start.

#### T-106: I-015 S1 — design statistics over recorded tasks
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: in the adaptive orchestration page's evaluation section, design `koteli-cli task stats`: what task records, the usage log, and `task.list` hold today with code citations; what is missing; the numbers ordered plan steps (S6) and the staged-work decision need; options (CLI over `task.list`; a daemon RPC; an offline record reader), constraints, unknowns, and a recommended build slice with observable acceptance; the gaps row. No production code.
- **Acceptance passed** (2026-11-11): the [design](../docs/core/adaptive-orchestration.md#statistics-over-recorded-tasks-design) holds evidence with code citations, the numbers S6 and the staged-work decision need, three options, a recommended build slice with observable acceptance, constraints, an unknown, and the accepted decisions; `python scripts/check_markdown_links.py` passes.

### I-014 Audit a file tool's link escape (closed 2026-11-11, feedback: approved)

#### T-105: I-014 S2 — record a file tool's link refusal, and refuse links in the working-tree store
- **Status**: ✅ done | **Priority**: high | **Area**: shared/infrastructure/agents/docs
- **Desc**: `RepoError::PathRefused` carries the project path policy's refusals (`From<ProjectPathError>` maps `policy_refusal()` cases to it); `read_file`, `write_file`, `edit_file`, and `data_analyze` record it as `project_path`; `WorkingTreeRepository` resolves read, write, exists, and commit paths without links.
- **Acceptance passed** (2026-11-11): unit tests map each `ProjectPathError` variant, record each tool's refusal (none for a missing file or an allowed write), and refuse a working-tree link for read, write, exists, and commit with nothing outside changed; each was seen failing against a deliberately broken implementation.
  Seen live: a scratch daemon chat turn's `read_file docs/link/secret` and `write_file docs/link/new.txt` (link to outside) were refused, and `koteli-cli audit` listed `denied project_path by policy: read docs/link/secret — symbolic links and reparse points are not allowed (…)` and the same for the write; `docs/missing.txt` was not recorded; the outside directory was unchanged.

#### T-104: I-014 S1 — design recording a file tool's link escape
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: in the security model page, design how a file tool learns, as typed data, that the repository refused its path because it leaves the project through a link, so it records a `project_path` denial: today's path flow with code citations; options (a typed `RepoError` variant; a repository port method checking an agent path; a core-level path-policy port the tool resolves through), constraints, unknowns, and a recommended build slice with observable acceptance; update the audit trail gaps row. No production code.
- **Acceptance passed** (2026-11-11): the [design](../docs/core/security-model.md#recording-a-file-tools-link-refusal-design) holds evidence with code citations, four options, a recommended build slice with observable acceptance, constraints, unknowns, and open decisions; `python scripts/check_markdown_links.py` passes.
  Seen in a throwaway unit test (reverted): `WorkingTreeRepository` read `link/secret` and wrote `link/planted` through a link to outside its root.

### I-013 Recover an interrupted commit (closed 2026-11-11, feedback: approved)

#### T-103: I-013 S2 — recover an interrupted commit at daemon start
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure/application/docs
- **Desc**: a filesystem commit writes a versioned `manifest.json` before staging and a `done` marker after its `commits.jsonl` line; `FilesystemRepository::recover_interrupted`, called once in daemon bootstrap after the journal lock, undoes an unfinished commit from it (or keeps a recorded one), refusing unchanged when a file was edited after the crash, a backup is missing, the version is unknown, or no manifest exists. Rollback residue stays refused.
- **Acceptance passed** (2026-11-11): fault-injection tests stop a commit at each of nine steps; recovery restores the tree byte-equal (before, or after once recorded), a second run is a no-op, and an edited file makes it refuse unchanged; each guard was seen failing against a deliberately broken implementation.
  Seen live: `kotelid` under gdb was killed by SIGKILL before installing `stage-1` of a two-file delegated commit (`src/a.rs` changed, `src/b.rs` missing); a plain restart logged `undid a commit a crash interrupted … restored=["src/a.rs", "src/b.rs"]`, `git status` showed the original tree, and a second delegation committed both files.

#### T-102: I-013 S1 — design recovering an interrupted commit
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: in the repository model page, design recovering a filesystem commit, rollback, or snapshot apply stopped by a crash: what a stop at each step leaves, with code citations; how `kotelid` and the CLI react to `InterruptedTransaction` today; options (manifest rolled back on open; rolled forward on open; refuse with a `koteli-cli` recovery command), constraints, unknowns, and a recommended build slice with observable acceptance; update the AO4 gaps row. No production code.
- **Acceptance passed** (2026-11-11): the [design](../docs/core/repository-model.md#recovering-an-interrupted-commit-design) holds evidence with code citations, four options, a recommended build slice with observable acceptance, constraints, unknowns, and open decisions; `python scripts/check_markdown_links.py` passes.
  Seen live: a scratch project with `.koteli/store/transactions/0192-residue/stage-0` made `kotelid` exit 1 with `failed to initialize repository: Repository contains interrupted transaction state`.

### I-012 One commit per split task (closed 2026-11-11, feedback: approved)

#### T-101: I-012 S3 — a coordinator's steps land as one commit
- **Status**: ✅ done | **Priority**: high | **Area**: agents/application/docs
- **Desc**: coordinator steps stage their change; once every current step merged, the coordinator proposes their staged changes as its own, so one validation, review, gate, and commit cover the split task; a failed step or combined change lands nothing. Plan: `.agents/plans/2026-11-11-coordinator-one-commit.md`.
- **Acceptance passed** (2026-11-11, live against the stub model with real cargo validation; gate passed): coordinator steps land as one commit: a split task whose later step fails leaves the project unchanged.
  Seen live: three targets ran as a coordinator of three steps; with a broken `src/c.rs`, a and b merged with `Staged`, c failed, `git status` stayed clean, and the journal held no `CommitAccepted`; with valid files all three changed under one `CommitAccepted`, reported `VERIFIED`.

#### T-100: I-012 S2 — implementer sub-tasks land with their parent's commit
- **Status**: ✅ done | **Priority**: high | **Area**: core/infrastructure/agents/application/docs
- **Desc**: a `spawn_subtask` child's validated change is staged into its parent's overlay and change list instead of committed; the parent's single commit lands both; a failed parent lands nothing; the report stops listing staged children as committed. Plan: `.agents/plans/2026-11-11-split-task-one-commit.md`.
- **Acceptance passed** (2026-11-11, live against the stub model with real cargo validation; gate passed): a scratch daemon where an implementer's sub-task passes and the parent then fails validation on its own file: the project's files are unchanged, the journal has no `CommitAccepted` for the sub-task, and the report says nothing landed; with a passing parent, both files land in one commit.
  Seen live: with a broken `src/b.rs` the sub-task merged with `Staged` passed, the parent failed `TypeCheck`, `git status` stayed clean, the journal held no `CommitAccepted`, and the report said the staged changes were discarded; with a valid one both files changed under one `CommitAccepted` and the report said `VERIFIED`.

#### T-099: I-012 S1 — design one commit per split task
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: in the adaptive orchestration page, design landing a parent's change and its sub-tasks' as one commit: today's behavior with code citations, options (children commit into the parent's overlay; children stage and the parent commits; per-child commits rolled back on parent failure), constraints, unknowns, and a recommended build slice with observable acceptance; update the AO4 gaps row. No production code.
- **Acceptance passed** (2026-11-11, links checked): the design holds each of the above, and `python scripts/check_markdown_links.py` passes.

### I-011 Elevated-risk criteria review (closed 2026-11-11, feedback: approved)

#### T-098: I-011 S1 — elevated-risk tasks with criteria are reviewed before they merge
- **Status**: ✅ done | **Priority**: high | **Area**: application/core/agents/docs
- **Desc**: widen the independent review's gate in `ReviewingPipeline` from high-risk tasks to elevated-risk tasks that state acceptance criteria; a grounded unmet criterion sends the change back; a dispute the reviewer still grounds stays a skipped `ReviewDispute` check that no longer says a human decides when none is asked; one benchmark scenario; design page, gaps rows, CHANGELOG.
- **Acceptance passed** (2026-11-11, live delegation against the stub model; benchmark; gate passed): a delegated elevated-risk task with criteria gets one independent review call before it merges; a criterion found unmet on a quoted line sends it back for another attempt; the report shows the review's verdict instead of "not checked by the system"; low-risk tasks and tasks without criteria make no review call.
  Seen live: `build.rs` (elevated) made one reviewer call, `Review` passed (1 of 1 criteria met), report line "The acceptance criteria were reviewed by an independent model", no raised-risk claim; `src/lib.rs` (low) made none and kept "not checked by the system". The benchmark's elevated-risk scenario merged after one review-driven retry with no human question.

### I-010 HTTP connection bound (closed 2026-11-11, feedback: approved)

#### T-097: I-010 S2 — a flood of idle HTTP connections cannot exhaust the daemon
- **Status**: ✅ done | **Priority**: high | **Area**: kotelid/docs
- **Desc**: the HTTP listener keeps at most 64 connections that have not made an authenticated request and closes the oldest at the cap; the connection metrics gain a `listener` label. Plan: `.agents/plans/2026-11-11-http-waiting-connections.md`.
- **Acceptance passed** (2026-11-11, live flood, 62,846 opened in 20 s; gate passed): under `ulimit -n 256` and 300 idle HTTP connections, an authenticated `GET /api/status` and `koteli-cli status` answer, the daemon's descriptors stay bounded, and `/metrics` counts HTTP evictions.
  Also seen: dashboard login and page answered in about 2 ms, an event stream opened before the flood stayed open, 77–79 descriptors, no `Too many open files`.

#### T-096: I-010 S1 — measure whether the HTTP listener closes idle connections
- **Status**: ✅ done | **Priority**: high | **Area**: kotelid/docs
- **Desc**: hold idle, never-requesting connections against `kotelid`'s HTTP listener under `ulimit -n 256`, as I-005 did for TCP, and record in the daemon throttling design's Unknowns whether and when hyper closes them, the daemon's descriptor count, and whether an authenticated request still answers.
- **Acceptance passed** (2026-11-11, measured live, recorded in the design's Unknowns): hyper keeps idle HTTP connections open (0/5 closed in 120 s); 300 held ones exhausted a 256-descriptor daemon in 4 s, timing out authenticated HTTP requests and failing `koteli-cli status` (exit 3) until the flood closed.

### I-009 chat undo pins (closed 2026-11-10, feedback: accepted)

#### T-095: I-009 S1 — a chat undo pins what it reverts and notifies running task workers
- **Status**: ✅ done | **Priority**: high | **Area**: application/docs
- **Desc**: under `kotelid`, `chat_agent.undo` commits through the same `PinningRepository` and `ChatPins` a daemon turn uses, so running task workers keep reading the replaced versions until their next model turn and get `TaskStaleByChat` (reused, `by_session` the conversation; user decision). Plan: `.agents/plans/2026-11-10-chat-undo-pins.md`.
- **Acceptance passed** (2026-11-10, journal and `get_task` shown live; the TUI's `/undo` and `koteli-cli task status` text not run live, see plan): a scratch daemon where a chat undo lands during a task worker's run; the journal shows `TaskStaleByChat` for the reverted file it read.

### I-008 audit tool-level points (closed 2026-11-10, feedback: accepted)

#### T-094: I-008 S3 — agent paths a tool refuses are recorded in the audit trail
- **Status**: ✅ done | **Priority**: high | **Area**: shared/agents/infrastructure/application/docs
- **Desc**: `read_file`, `data_analyze`, `write_file`, `edit_file` given a path that is not a project path, and a daemon turn's `bash` given a `workdir` outside the workspace, publish a `SecurityDecision` with the new point `project_path` naming the path as given; repository-internal resolutions are not recorded (user decision). Chat turns' file tools get the turn's recorder. Plan: `.agents/plans/2026-11-10-audit-project-path.md`.
- **Acceptance passed** (2026-11-10, journal record shown live; the `audit --denied` listing UNVERIFIED live, see plan): a scratch daemon where a turn's file tool is given an escaping path; the journaled decision shows `project_path`, the session, the path, and the reason, and a valid missing file adds none.

#### T-093: I-008 S2 — command tool values the tool refuses are recorded in the audit trail
- **Status**: ✅ done | **Priority**: high | **Area**: shared/infrastructure/docs
- **Desc**: Under `kotelid`, a value an operator command tool refuses before running (NUL, leading `-` or `@`, absolute or parent path, over 4096 characters) publishes a `SecurityDecision` with the new point `command_value`, subject `<tool>.<parameter>`, and the failed check as reason, never the value; malformed calls are not recorded. Plan: `.agents/plans/2026-11-10-audit-command-value.md`.
- **Acceptance passed** (2026-11-10, journal record shown live; the `audit --denied` listing UNVERIFIED live, see plan): a scratch daemon where a turn's command tool call is refused for its value; the journaled decision shows `command_value`, the session, `<tool>.<parameter>`, and the reason, and the value appears nowhere in it.

#### T-092: I-008 S1 — shell-policy refusals are recorded in the audit trail
- **Status**: ✅ done | **Priority**: high | **Area**: shared/core/infrastructure/application/docs
- **Desc**: Under `kotelid`, a chat turn's `bash` or command tool refused by policy before its process starts publishes a `SecurityDecision` with the new point `shell_policy`, naming the conversation; the record holds no command text or argument value. Plan: `.agents/plans/2026-11-10-audit-shell-policy.md`.
- **Acceptance passed** (2026-11-10, journal record shown live; the `audit --denied` listing itself UNVERIFIED live, see plan): a scratch daemon where a turn's command is refused by the shell policy; `koteli-cli audit --denied` lists it as `shell_policy` with the session, subject, and policy reason, and no command text.

### I-007 chat-turn commits (closed 2026-11-10, feedback: accepted)

#### T-091: I-007 S1 — a chat turn's commit pins what it replaces into running task workers
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/agents/docs
- **Desc**: Under `kotelid`, chat turns commit through the daemon's `PinRegistry`, so a running task worker keeps reading the versions a chat commit replaced for the rest of its model turn and is told at its next turn. Pin cap, advance-at-next-turn, and `reads_unchanged` unchanged; standalone chat unchanged. Plan: `.agents/plans/2026-11-10-chat-commit-pins.md`.
- **Acceptance passed**: a scratch daemon where a chat turn commits a file a running worker reads mid-turn: the worker reads the old bytes, its next turn names the file, and `reads_unchanged` still guards its commit. Shown live 2026-11-10 (plan progress log); gate green.

### T-089 to T-090: I-006 stable snapshot reads (closed 2026-11-10, feedback: accepted)

#### T-090: I-006 S2 — a task worker reads one version of the project per model turn
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/agents/docs
- **Desc**: Build the accepted stable-snapshot-read design: commit pre-images pinned into running task-worker overlays, reads that prefer them, the pin advancing at the worker's next model turn with its notice, a byte cap, `reads_unchanged` unchanged. Task commits only; chat-turn commits are S3 (user choice 2026-11-10). Plan: `.agents/plans/2026-11-10-stable-snapshot-reads.md`.
- **Acceptance passed**: unit, worker, and full-gate tests, and a live scratch daemon where B's turn read the pinned `src/a.rs` while A committed, then got the notice and the new version (plan progress log).

#### T-089: I-006 S1 — a stable snapshot read design, accepted
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: Research a task worker's read path, the `reads_unchanged` commit check, impact notices, and resume, and write a stable-snapshot-read design in `docs/core/consistency-model.md`: evidence, options, a recommended shape, constraints, unknowns, and the decisions to accept. No production code.
- **Acceptance passed**: the user accepted all four decisions on 2026-11-10.

### T-087 to T-088: I-005 daemon throttling (closed 2026-11-10, feedback: accepted)

#### T-088: I-005 S2 — a flood of waiting connections cannot exhaust the daemon
- **Status**: ✅ done | **Priority**: high | **Area**: kotelid/docs
- **Desc**: `serve_tcp` keeps at most 64 connections waiting to authenticate and closes the oldest when a new one would exceed it; authenticated connections are untouched; `GET /metrics` gains `koteli_connections_waiting` and `koteli_connections_evicted_total`. Plan: `.agents/plans/2026-11-10-waiting-connections.md`.
- **Acceptance passed**: unit and connection tests, the full gate, and a live flood under `ulimit -n 256` during which `status` kept answering and `/metrics` counted the evictions (see the plan's progress log).

#### T-087: I-005 S1 — a daemon throttling design, accepted
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: Research the daemon's TCP and HTTP connection handling and write a throttling design in `docs/core/security-model.md`: evidence (connection and request handling, a measured local flood, client behavior on refusal), options, a recommended shape, constraints, unknowns, and the decisions to accept. No production code.
- **Acceptance passed**: the user accepted all four decisions on 2026-11-10.

### T-085 to T-086: I-004 durable audit trail (closed 2026-11-10, feedback: accepted)

#### T-086: I-004 S2 — security decisions are recorded and readable
- **Status**: ✅ done | **Priority**: high | **Area**: shared/core/infrastructure/agents/application/client/cli/docs
- **Desc**: `Event::SecurityDecision` published by worker write-scope checks, repository capability checks, handed-off writes, child authority refusals, chat confirmations, pre-allowed turns, worker approvals, and the merge gate; `koteli-cli audit` lists them from the journal. Plan: `.agents/plans/2026-11-10-audit-trail-decisions.md`.
- **Acceptance passed**: unit tests per point, the full gate, and a live scratch daemon whose `audit` showed an out-of-scope write denial and a declined confirmation before and after a restart (see the plan's progress log).

#### T-085: I-004 S1 — a durable audit trail design, accepted
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: Research the security decision points and write the audit trail design in `docs/core/security-model.md`: evidence (decision points, how often each fires, what each knows, sensitive content), options, a recommended shape, constraints, unknowns, and the decisions to accept. No production code.
- **Acceptance passed**: the user accepted all four decisions on 2026-11-10.

### T-083 to T-084: I-003 durable event journal (closed 2026-11-10, feedback: accepted)

#### T-084: I-003 S2 — events survive a daemon restart
- **Status**: ✅ done | **Priority**: high | **Area**: core/infrastructure/application/docs
- **Desc**: `FileEventJournal` (JSON Lines segments under the project's runtime directory, memory as a 4096-record cache, cursor continuity, batched sync, rotation, age/size pruning, a lock) becomes `kotelid`'s journal; `EventBus` masks known secret shapes before append and broadcast; `[events]` config. Plan: `.agents/plans/2026-11-10-file-event-journal.md`.
- **Acceptance passed**: unit tests, three hand mutants, and a live restart through a scratch daemon (see the plan's progress log).

#### T-083: I-003 S1 — a durable event journal design, accepted
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: Research the event journal and write its durable design in `docs/core/event-system.md`: evidence (wiring, readers, measured volume, sensitive content), options, a recommended shape, constraints, unknowns, and the decisions to accept. No production code.
- **Acceptance passed**: the user accepted the revised design on 2026-11-10.

### T-081 to T-082: I-002 complexity-scored model tiers (closed 2026-11-10, feedback: approved)

#### T-082: I-002 S2 — a task runs on the model of its complexity tier
- **Status**: ✅ done | **Priority**: high | **Area**: application/infrastructure/docs
- **Desc**: `model_profile` starts at the task's declared risk profile, else at the `fast`/`balanced`/`powerful` profile its plan's complexity tier names when `agents.toml` declares it, else at the task's own profile; escalation follows from there. Plan: `.agents/plans/2026-11-10-tier-routing.md`.
- **Acceptance passed**: factory tests and a live run through a scratch daemon (see the plan's progress log).

#### T-081: I-002 S1 — each delegated task gets a complexity score
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/protocol/cli/docs
- **Desc**: A pure `koteli_core::task_complexity::score` over targets, code-graph dependents and coupling, risk factors, areas, and kind gives each attempt's plan a 0.00–1.00 score, a tier (fast/balanced/powerful), and its factors; `task status` shows a `Complexity` row. No routing change. Plan: `.agents/plans/2026-11-10-task-complexity-score.md`.
- **Acceptance passed**: unit tests and a live run through a scratch daemon (see the plan's progress log).

### T-079 to T-080: I-001 impact analysis (closed 2026-11-10, feedback: ok)

#### T-080: I-001 S2 — a commit tells running tasks that read its dependents
- **Status**: ✅ done | **Priority**: high | **Area**: core/shared/agents/application/protocol/cli/docs
- **Desc**: On a task's commit the runtime asks `BehaviorFactory::file_dependents` (the task code graph's `module_graph` dependents, one hop, index not refreshed) for files naming the changed `.rs` files; each other running task that read such a file, unchanged, and has not read the changed file at its committed version gets the edges in its `StaleReads` notice, on its attempt's `StaleRead.affected`, and on `TaskStale.affected`. `task status` shows `affected: y.rs:3 uses x.rs`. Plan: `.agents/plans/2026-11-05-impact-dependents.md`.
- **Acceptance passed**: runtime test with a task reading only a dependent; live run through a scratch daemon (see the plan's progress log).

#### T-079: I-001 S1 — a commit tells running tasks their reads went stale
- **Status**: ✅ done | **Priority**: high | **Area**: core/shared/agents/application/protocol/cli/docs
- **Desc**: When a task commits, the runtime checks every other running task's worker overlay (`AgentBehavior::read_log`) for changed files read at a replaced version; each gets `Message::StaleReads` before its next model turn, its running attempt records a `StaleRead`, and `Event::TaskStale` is published. `task status` shows `stale:` per attempt. Plan: `.agents/plans/2026-11-05-impact-stale-reads.md`.
- **Acceptance passed**: runtime test with overlapping tasks; live run through a scratch daemon (see the plan's progress log).

### T-050 to T-078: adaptive orchestration (ADR-0013) and recursive spawning

#### T-078: Roadmap 4.1 follow-up — a finished sub-task gives its unused tokens back to its parent (ADR-0013 AO3b)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/agents/application/docs
- **Desc**: The factory's `TaskSpend` records each worker attempt's `TokenMeter` and gateway tokens per task and adds the task's review tokens; `TokenMeter::used` is the attempt's spend plus what its children still hold. When a child ends, `spawn_subtask` releases `share − used` on the parent's meter and its result says how much the child used and gave back; a child with no recorded attempt (a coordinator) or one over its share gives nothing back. Plan: `.agents/plans/2026-10-29-child-token-return.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-077: Roadmap 4.1 follow-up — a parent's spent tokens come out of its sub-agents' share (ADR-0013 AO3b)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/agents/application/docs
- **Desc**: `koteli_core::tool_loop::TokenMeter` records an attempt's own spend (the tool loop, after every response) and the tokens reserved for its sub-tasks (`spawn_subtask`); a child gets half of `max_tokens − spent − reserved`, and the loop stops once `spent + reserved` passes `max_tokens`. The factory gives one meter to each worker and its `spawn_subtask`. Plan: `.agents/plans/2026-10-29-parent-spend-budget.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-076: Roadmap 4.2 N1 — an implementer disputes a review finding with evidence (ADR-0013 AO7)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/agents/infrastructure/application/docs
- **Desc**: `koteli_core::dispute` holds each task's open review findings and its implementer's disputes (`DisputeLedger`), grounds a dispute on a line of the change, and turns a finding both sides still ground into a skipped `ReviewDispute` check. The factory offers `dispute_review` only after a review found criteria unmet; the reviewer sees weighed disputes; `CompletionGate::decide` receives the checks so the human's question quotes the dispute; the report quotes it up to 600 characters. Plan: `.agents/plans/2026-10-29-review-disputes.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-075: Roadmap 4.1 R3 — a parent ends its sub-agents and answers for their output (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application/docs
- **Desc**: An attempt that ends without a commit (agent error, timeout, failed validation, retry, exhausted retries) cancels its agents' unfinished children through the cancel cascade (`Runtime::cancel_children_of`); merged children keep their commits. The delegation reads every descendant through `Task.parent`; its verification is the weakest of each current descendant's and of the task's own checks unless its sub-tasks took all its targets, and the `Checks` line lists the task's own then. A task that did not merge says which files its sub-tasks committed. Decisions: retried attempts cancel too; merged children are kept and reported. Plan: `.agents/plans/2026-10-29-parent-owns-children.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-074: Roadmap 4.1 R2 — limits for sub-agents and their budgets (ADR-0013 AO4b)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/agents/application/docs
- **Desc**: `koteli_core::authority::SpawnLimits` replaces the fixed depth: `[orchestration]` in `koteli.toml` sets `max_depth` (default 3, `2..=5`) and `max_children_per_task` (default 4, `1..=16`), out-of-range or unknown keys stop the daemon. The runtime refuses a chain past the depth and an implementer attempt's child past the count (`TooManyChildren`; a coordinator's plan steps are not counted), and cuts a child's deadline to its parent's end. `spawn_subtask` gives each child half of the tokens earlier children left and refuses below the 16 000 floor. Plan: `.agents/plans/2026-10-28-recursive-spawning.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-073: AO2h — clients show the plan the system chose for a task (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol/application/cli/tui/gui/docs
- **Desc**: `TaskSummary` gains an optional `plan` (`TaskPlan`: mode, runs_as, steps, reasons, unresolved; no gateway rationale), filled by `TaskService` from the factory's `PlanLog`; `PlanLog::get` lets the delegation read a plan without removing it. `TaskPlan::line` words it for `koteli-cli task status` (Plan row) and the TUI and GUI task details (Plan line) (decision A, taken on "continue impl"). Plan: `.agents/plans/2026-10-28-task-plan-clients.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-072: AO2g — the independent review's tokens count against the task's budget (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: application/docs
- **Desc**: `ReviewingPipeline` keeps the provider's `token_usage` of every answered review (malformed answers too) and adds it per task to a bounded in-process `ReviewSpend` that the factory owns; the factory charges a task's recorded review tokens with the gateway's to each attempt it builds, refusing a budget they used up (`SpentBudget`, decision A). The delegation takes the task's and its sub-tasks' review tokens into the report's `Usage:` (`(N by the reviewer)`); the benchmark asserts 10 tokens per review in every scenario. Plan: `.agents/plans/2026-10-28-review-tokens-budget.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-071: AO5f — the TUI and GUI task views show risk, verification, and checks (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol/cli/tui/gui/docs
- **Desc**: `TaskCheck::line` (moved from the CLI's `check_value`) and `TaskSummary::risk_label` in `koteli_protocol` word the evidence for every client. The TUI task list gains a Verified column and its detail a Risk/Verification line and up to 8 check lines (the info block sized to them); the GUI task row gains the state and its detail Risk, Verification, and a checks list (decision A: both clients). Plan: `.agents/plans/2026-10-28-ui-task-evidence.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-070: AO5e — `task status` shows a task's risk, verification state, and checks (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: protocol/application/cli/docs
- **Desc**: `TaskSummary` gains optional `risk`, `verification`, and `checks` (`TaskCheck`), skipped when empty and defaulted when absent; `RuntimeTaskApi::readings` returns each task with its recorded checks from one snapshot, and `task_summary` derives the state with `verification::assess`. `koteli-cli task status` prints Risk, Verification, and `Check <name>` rows (messages one line, cut at 200 chars); `task list` adds a Verification column (decision A). A project-mode daemon test reads the evidence through `get_task`. TUI and GUI unchanged. Plan: `.agents/plans/2026-10-28-task-status-evidence.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-069: AO2f — the policy gateway's tokens count against the task's budget (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: application/docs
- **Desc**: `policy_gateway::ask` returns the provider's `token_usage` with its result (malformed answers too); `GatewayOutcome` carries it, and the factory builds the worker or coordinator from a copy of the task whose `max_tokens` is reduced by it, refusing a budget the gateway used up (decision A). `PlanRecord.gateway_tokens` feeds the plan line (`N tokens from the task's budget`) and the report's `Usage:` (`(N by the policy gateway)`); the benchmark asserts both gateway scenarios count them. Plan: `.agents/plans/2026-10-28-gateway-tokens.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-068: AO6d — re-assess risk from the files a change actually writes (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/infrastructure/application/docs
- **Desc**: `task_risk::assess_changes` adds each changed path's risk factors to the declared ones (never lowering the level); `TransactionalWorkflowDriver::complete_task` validates (and so reviews) and gates a copy of the task carrying it, logging `changed files raised the task's risk` (decision A: review and gate, not refuse). The delegation report's risk line says when the written files raised it, and its high-risk merge warning also applies when the gate was asked. Benchmark scenario 10: a `src/` change writing `src/auth/session.rs` is reviewed on its two security checks and gated. Plan: `.agents/plans/2026-10-28-changed-file-risk.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-067: AO7c — the review adds specialist checks for why a change is high-risk (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application/docs
- **Desc**: `review::specialist_checks` writes `[security]` checks for a security-sensitive target and a `[persisted format]` check for a persisted-format one, each kind once; the reviewer numbers them after the delegator's criteria and reviews both, so a high-risk task without criteria is still reviewed. A grounded unmet specialist check is sent back like a criterion (decision A). The benchmark's scripted reviewer answers every numbered check and asserts `3 of 3 criteria met`. Plan: `.agents/plans/2026-10-28-specialist-checks.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-066: AO3b — a split task's sub-tasks share its token budget (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/agents/docs
- **Desc**: `execution_plan::split_tokens` divides a task's `max_tokens` among its steps by target count (decision A), each at least 16 000, summing to the total (equal shares when the floor cannot hold); `CoordinatorAgent` gives each child its share and a re-plan's joined child the replaced shares, and logs each child's budget. Previously every child copied the full budget. Plan: `.agents/plans/2026-10-28-step-budgets.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-065: AO2e — Python and JS/TS targets that import each other stay together (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application/docs
- **Desc**: `reference_coupling` adds import edges by source extension: Python `import`/`from … import` (absolute modules matched by path suffix, decision A; relative from the package) and JS/TS relative specifiers in `import`/`export … from`, `require`, and `import()`, resolved with the usual extensions and `index` files. Benchmark scenario 9 plans a module and its importer as one step without a gateway call. Plan: `.agents/plans/2026-10-28-import-coupling.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-064: AO2d — targets that link to or name each other stay together (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: core/application/docs
- **Desc**: `koteli_core::reference_coupling::references` finds Markdown links resolving to another target and whole-path mentions of another target in each file target's text; the factory reads the file targets (≤ 256 KiB, UTF-8) and adds those edges to the coupling before the policy decides, keeping it incomplete (decision A). The edges are logged (`references=`) and named in the plan line; benchmark scenario 8 shows linked docs planned as one step without a gateway call. Plan: `.agents/plans/2026-10-28-reference-coupling.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-063: AO2c — the delegation report states the plan the system chose (ADR-0013)
- **Status**: ✅ done | **Priority**: medium | **Area**: application/docs
- **Desc**: `ApplicationBehaviorFactory` records each compiled plan (mode, shape, steps, reasons, unresolved, gateway outcome) in an in-process `PlanLog` bounded to 1 024 tasks (decision A, no wire change); the delegation takes its root's and children's records on settle and the report adds `Plan (by the system): …`, the gateway's rationale labelled as model output and cut to 200 characters. The benchmark now reads the mode from that line. Plan: `.agents/plans/2026-10-28-plan-decision.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-062: AO7b — the independent review runs on a `reviewer` profile when configured (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: application/infrastructure/docs
- **Desc**: `ReviewModels for ApplicationBehaviorFactory` uses the `reviewer` profile's provider and model when `agents.toml` defines it, else the task's own; a `reviewer` profile that fails to resolve skips the review rather than fall back. Passed and skipped reviews end `; reviewed by profile reviewer (<model>)` or `the implementer's model (<model>)`. The seeded `agents.toml` has a commented `[agent.reviewer]`; the benchmark installs the factory and asserts the label (decision A, a new reserved profile name). Plan: `.agents/plans/2026-10-28-reviewer-profile.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-061: AO8a — offline orchestration benchmark; retried workers see their feedback (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: agents/application/docs
- **Desc**: `orchestration_benchmark` runs seven scripted scenarios end to end (delegation, policy, coordinator, runtime, workflow, review, gate, re-plan) and asserts a scorecard row per scenario, zero missed critical errors, and zero wrong modes. Building it found that `task.retry_feedback` never reached a worker; `worker/context.rs` now adds each entry as untrusted data after the instruction (decision A). Plan: `.agents/plans/2026-10-28-orchestration-benchmark.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-060: AO7a — independent review of high-risk changes (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/docs
- **Desc**: `koteli_core::review` parses a reviewer's per-criterion verdicts, downgrades an `unmet` that quotes no line of a changed file to unclear, and yields the `Review` check (soft failure on a grounded unmet, passed with counts otherwise, skipped with a reason); `assess` ignores a passed or skipped `Review`. `ReviewingPipeline` runs it after the inner checks accept a high-risk change, asking the task profile's model with the task's words and the changed files only. A grounded unmet sends the change back to its implementer (decision A). Plan: `.agents/plans/2026-10-28-independent-review.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-059: AO6c — re-plan a split task when a sub-task fails on missed coupling (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/agents/application/docs
- **Desc**: `koteli_core::re_evaluation::missed_coupling` finds the other steps a failed sub-task's recorded failed checks name (bounded path match; a refused completion gate never counts); `CoordinatorAgent` then re-plans once, joining those steps into one sub-task, cancelling only the named unfinished siblings while unrelated steps keep running (decision A), and logs `plan re-evaluated`. The delegation report marks replaced sub-tasks `superseded`, leaves them out of the verification state and checks line, and adds `Plan re-evaluated by the system: …`. Plan: `.agents/plans/2026-10-28-re-evaluation.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-058: AO4b/AO6b — `approve:unverified-merge` and the completion gate (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/infrastructure/application/docs
- **Desc**: `Grant::Approve(Approval::UnverifiedMerge)` exists and `Authority::compile` never issues it. Between an accepted validation and the commit, `TransactionalWorkflowDriver` asks its `CompletionGate` about a high-risk task whose checks assess below `VERIFIED`; the daemon's `ChatApprovals` asks the delegating chat's human with a `merge_unverified` confirmation. Allow merges and records a passed `CompletionGate` result; deny, timeout, or no human (`RefuseAll`, decision 1A) is a fatal validation failure. `ask --yes` counts as approval (decision 2A). Plan: `.agents/plans/2026-10-28-completion-gate.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-057: AO6a — verification states derived from recorded checks (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/docs
- **Desc**: `koteli_core::verification::assess` maps a task's recorded checks to `VERIFIED`, `PARTIAL`, `UNVERIFIED`, or `FAILED`, and `Verification::weakest` gives a split task its weakest child's. The runtime logs `task verification`; the delegation report states it in the merged headline and a `Verification (by the system):` line, warns on a high-risk merge below `VERIFIED`, and marks acceptance criteria as not checked. Report only, no refusals (plan A). Plan: `.agents/plans/2026-10-28-verification-state.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-056: AO5b — check results as runtime evidence (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/infrastructure/application/docs
- **Desc**: `WorkflowResult::Committed { commit, checks }` keeps every validation result a change was accepted on; the runtime records each task's results from its latest validated attempt and serves them as `RuntimeSnapshot::checks`; the delegation report adds `Checks (run by the system):` per task or sub-task, skipped checks with their reason. Plan: `.agents/plans/2026-10-28-check-evidence.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-055: AO5a — state deltas to a delegating chat (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/docs
- **Desc**: `koteli_core::state_delta::classify` sorts journaled events into progress, critical, and evidence deltas; `DeltaLog` numbers them per root by journal cursor and drops duplicates. `run_coding_task`'s wait sends critical lines at once (bounded 1 s send), folds routine progress at 1 Hz, follows the agents that ran its tasks to catch their commits, resyncs after a retention gap, and drains to the journal's end once the outcome is known; the tool result lists evidence and critical events. Plan: `.agents/plans/2026-10-28-state-deltas.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-054: AO4a — typed authority and child admission (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/docs
- **Desc**: `koteli_core::authority::Authority::compile(task, plan, agent)` gives each agent a role (manager for a coordinator, implementer for a worker) and typed grants (`read:**`, `write:<target>`, `execute`, `network`, `spawn:implementer`) expiring at the task's deadline. The factory attaches it to each behavior; the worker's repository enforces its file grants; the runtime registers it and refuses a child outside it (`RuntimeError::ChildOutsideAuthority`), dropping it when the agent ends. Plan: `.agents/plans/2026-10-28-authority-protocol.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-053: AO2b — the policy's LLM gateway (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/application/docs
- **Desc**: when a decision is unresolved (unknown coupling, 2–12 targets), the factory asks the task's model which targets must change together (`crates/application/src/agent/policy_gateway.rs`); `task_policy::decide_with_answer` uses the answer's groups only to join the task's own targets, ignoring a high-uncertainty answer. A task with a parent runs its plan step on one worker. The outcome is logged. Plan: `.agents/plans/2026-10-28-policy-gateway.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-052: AO3 — execution plans grouped by coupling (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/agents/application/docs
- **Desc**: `koteli_core::execution_plan::compile` turns the mode decision into steps; targets joined by call edges (`Coupling { edges, complete }` from the code graph) share a step. `CoordinatorAgent` runs one child per step and refuses a plan that does not cover each writable target exactly once. The delegation report names every target of a child. Plan: `.agents/plans/2026-10-28-execution-plans.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-051: AO2 — rule-based policy engine and coupling-aware routing (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: core/agents/application/docs
- **Desc**: `koteli_core::task_policy::decide(task, coupling)` replaces the file-count routing rule: at most one target or coupled targets → Single on one worker; high risk → Full Orchestrated (runs on the coordinator until AO3/AO7); otherwise Small Multi-Agent on the coordinator. `CodeGraphService::target_coupling` finds confident call edges between target `.rs` files (`Unknown` for directory, non-Rust, unindexed targets or a stale graph, recorded as unresolved). The worker accepts several writable targets. The decision is logged. LLM gateway deferred. Plan: `.agents/plans/2026-10-28-policy-engine.md`.
- **Acceptance passed**: see the plan's progress log.

#### T-050: AO1 — task brief, rule-based risk, and acceptance criteria (ADR-0013)
- **Status**: ✅ done | **Priority**: high | **Area**: shared/core/agents/application/docs
- **Desc**: `Task.brief` holds acceptance criteria, constraints, and a `RiskAssessment` that `koteli_core::task_risk` derives from writable targets (security/secret/key, migration/schema/SQL → high; build/dependency/CI config, directory scopes → elevated). `run_coding_task` takes optional `acceptance_criteria`/`constraints`; a high-risk delegation without criteria is refused before submission; the report names elevated/high risk; workers see the lists; coordinator children and retries inherit the brief. Plan: `.agents/plans/2026-10-28-task-descriptor.md`.
- **Acceptance passed**: focused tests per crate (assessor table, argument parse/refuse, gate refuse/accept, prompt, inheritance, serde compatibility); full gate (10 steps); strict Clippy on Rust 1.99.1; live on a stub model (refused without criteria, merged with them, worker prompt lists both).

### T-027 to T-049: chat-first daemon, code graph, sessions

#### T-049: Sessions own orchestration; scripted ask; Phase 3 image and command tools
- **Status**: ✅ done | **Priority**: high | **Area**: core/protocol/application/daemon/clients/docs
- **Desc**: Landed through PRs #40–#66, each with a plan in `.agents/plans/`. Tasks record their session and only agents create them (ADR-0012, `2026-10-22-session-graph.md`); `koteli-cli ask` runs one daemon turn for scripts and reports its tasks (`2026-10-26-scripted-ask.md`, `2026-10-26-ask-owns-its-tasks.md`); the daemon keeps the agent graph and the TUI, GUI, and dashboard show it per session (`2026-10-27-daemon-graph-store.md`, `2026-10-26-gui-session-graph.md`, `2026-10-27-graph-large-and-accessible.md`); `describe_image`/`create_image` (`2026-10-28-images.md`) and operator `[[command_tool]]` entries (`2026-10-28-command-tools.md`).
- **Acceptance passed**: each PR's gate and live checks are recorded in its plan's progress log.

#### T-048: Repository-wide quality pass (bugs, duplication, process, docs)
- **Status**: ✅ done | **Priority**: high | **Area**: core/infrastructure/application/daemon/clients/ci/docs
- **Desc**: Five phases. (1) Bugs: shutdown quiesces in-flight commits; `auto_compact_threshold` drives the context warning; `TaskStateCategory` fixes GUI/TUI state colours and running count; errored completions render as failures; CLI `[y/N]`; TUI never overwrites an unparsable `koteli.toml`; `WorkingTreeRepository` lock poisoning is typed. (2) CLI named `koteli-cli` in help/hints/docs; CI runs `--all-targets` + `--doc` with `--locked`. (3) One SSE stream driver and request builder for model adapters; shared repository, tool-output, web, and api-key helpers; working-tree commit checks before writing. (4) Shared daemon error codes/task-id parsing/health mapping, event-line tone, truncation; TUI thinking buffer bounded; TUI/GUI input validation aligned. (5) Stale docs fixed (permissions, `run_command`, ports, statuses, paths, RPC table, limits), release how-to added.
- **Acceptance passed**: success + failure tests per behaviour change; strict Clippy and `test --workspace --all-targets` green on Linux (GUI included locally); boundary/graph/link scripts green. Windows-only `terminal_acceptance` not run.

#### T-047: Phase-3 tools — `data_analyze` text charts, writing recipes (Roadmap 3.1/3.2)
- **Status**: ✅ done | **Priority**: medium | **Area**: agents/application/docs
- **Desc**: `data_analyze` gains `format: summary | vega | svg` — Vega-Lite bar spec or SVG bar chart of the first numeric column (CSV/JSON, quoted-field-aware parsing, bucket-capped pre-render so output stays well-formed in the 8 KiB budget). Read-gated, non-destructive, text-only; charts persist via `write_file`. `transform_content`/`generate_document` ship as documented recipes over `read_file`/`write_file` (no new tool/catalog churn). Conversational-agent tool table synced (`bash`, `write_file`, `data_analyze` schemas); roadmap 3.1/3.2 ticked; changelog synced.
- **Acceptance passed**: TDD red→green (vega well-formed JSON, svg open/close tags + budget, 200-row bucket cap with total noted, non-numeric/unknown-format rejects, quoted-comma CSV); focused `test -p koteli-agents`, full `test --workspace --all-targets`, strict Clippy, `check_dependency_boundaries.py`, markdown links green.

#### T-046: Stream `run_coding_task` progress into the turn (Roadmap 1.3)
- **Status**: ✅ done | **Priority**: high | **Area**: core/protocol/application/cli/tui
- **Desc**: Delegations subscribe to their task's events from the submission cursor and forward thinking/tool/output/build/test lines as display-only `ToolProgress` (`task_id`-correlated, truncated, 1 Hz, drop-on-full); retention gaps silence progress only. New `ChatEvent`/`ChatAgentEvent` variants with conversion round-trips; CLI dims lines under the tool block; TUI appends to the running entry (heading + newest 20). The turn publishes its event channel through a shared sink and releases it before joining the forwarder, so no retained sender wedges the turn. Roadmap 1.3, conversational-agent docs, gaps ledger, and changelog synced.
- **Acceptance passed**: TDD red→green per slice (stream/silent/gap/saturated delegations, progress-line filter/truncate, sink set/deliver/drop, turn release, CLI render, TUI attach/orphan/trim, protocol round-trips); focused `test -p koteli-core/koteli-protocol/koteli-application/koteli-cli/koteli`, full `test --workspace --all-targets`, strict Clippy, `check_dependency_boundaries.py`, markdown links green.

#### T-045: Phase-1 generalization (neutral prompts, catalog, non-Rust validation, `data_analyze`)
- **Status**: ✅ done | **Priority**: high | **Area**: agents/application/infrastructure/core
- **Desc**: Language-neutral worker prompt with opt-in Rust/binary hint (`is_code_target`); `Cargo.toml` auto-inject only for code targets. `planned_turn_tools` data-driven turn table with permission-matrix parity test. Non-Rust workspaces skip cargo checks; UTF-8 covers all text. New read-gated `data_analyze { path, max_rows? }` (bounded CSV/JSON summary). Roadmap 1.1/1.4 ticked; worker/conversational/workflow/security docs synced.
- **Acceptance passed**: TDD red→green per slice (prompt, catalog parity, non-Rust skip + invalid-UTF8 reject, CSV stats + missing/invalid-JSON reject); focused `test -p koteli-agents/koteli-application/koteli-infrastructure/koteli-core`, full `test --workspace --all-targets`, strict Clippy, `check_dependency_boundaries.py`, markdown links green.

#### T-044: Semantic World architecture docs (ADR-0010)
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Desc**: Brought the proposed semantic architecture into `docs/semantic/`
  (16 pages, conformed to the document manifest, each labelled Future or
  Partial with what exists today), accepted it as the direction in ADR-0010,
  mapped it onto the current runtime in `architecture/architecture.md`, merged
  its better parts into the consistency, agent, and memory models and the
  roadmap, and superseded the old memory hierarchy.
- **Acceptance passed**: local-link check across all docs; every factual
  "exists today" note checked against code or an existing page.

#### T-043: Daemon lifecycle: background start and health probe
- **Status**: ✅ done | **Priority**: low | **Area**: daemon
- **Desc**: `kotelid --daemonize` relaunches itself detached (Windows
  detached process with its standard handles kept private; Unix new process
  group), logs to `~/.koteli/kotelid.log`, and returns once the daemon
  publishes its endpoint and answers the token-free `GET /healthz`. The daemon
  stops gracefully on `SIGTERM` on Unix. `daemon.json`'s `pid` is the PID
  record; shutdown deadlines already existed.
- **Acceptance passed**: argument-filtering and readiness tests; a live
  Windows run returned in under a second with its output captured, served
  `/healthz` and the CLI after the parent exited, and reported a failed start
  with the log tail and exit 1.

#### T-042: OpenAPI document for the HTTP API
- **Status**: ✅ done | **Priority**: low | **Area**: daemon/docs
- **Desc**: OpenAPI 3.1 in `apps/kotelid/web/openapi.json`, served at
  `/api/openapi.json`, covering auth, errors, and the SSE stream.
- **Acceptance passed**: the documented and declared routes are equal, and
  every documented operation is served (neither 404 nor 405); the test fails
  when an operation is removed from the document.

#### T-041: CLI waits survive a dropped event stream
- **Status**: ✅ done | **Priority**: low | **Area**: cli
- **Desc**: `task create --connect` reopens a lost stream from the next
  undelivered event, up to three times, then exits 3 naming the task and
  `koteli task status <id>`.
- **Acceptance passed**: reopen, give-up, repeated-drop, and no-retry-on-
  other-errors tests; the reopen test fails with reconnection disabled.

#### T-040: Authenticate daemon clients (ADR-0009)
- **Status**: ✅ done | **Priority**: high | **Area**: daemon/client/cli/security
- **Desc**: A per-start 256-bit token in `~/.koteli/auth/<tcp-port>.token`
  (user-only, removed on exit, never in a project or `daemon.json`); TCP
  connections must `authenticate` first or are refused and closed; HTTP needs
  a bearer token or the `koteli_session` cookie, set by the login link
  `koteli dashboard` prints; the dashboard says when its session ended.
- **Acceptance passed**: token, gate, session-rule, login-flow, redaction,
  and dashboard-link tests (the gate test fails with the gate disabled); a
  live daemon refused a token-less and a wrong-token connection and served
  the CLI and a cookie-holding browser client; the ConPTY suite passes
  against the authenticating daemon.

#### T-039: Code-graph tools for task workers
- **Status**: ✅ done | **Priority**: low | **Area**: application
- **Desc**: Workers granted `read` get `find_symbol`, `find_references`, and
  `call_graph` over their private overlay, so queries see their own
  unmerged edits.
- **Acceptance passed**: a factory test finds a function the worker only
  staged, and fails when the tools get a fresh overlay instead.

#### T-038: Automatic compaction that helps, once
- **Status**: ✅ done | **Priority**: medium | **Area**: tui
- **Desc**: Automatic compaction now cuts history to half its trigger, less
  the request's fixed part and the summary budget, instead of the manual
  half-window target; it runs only when the compacted request leaves room
  for another turn below the trigger, waits quietly while only one turn
  exists, and otherwise warns once per tab that the window is too small. The
  ConPTY fixture uses a window where compaction can help (8000) and detects
  compaction by the context gauge dropping, not by transient notice text.
- **Acceptance passed**: model tests for each outcome (the next-turn test
  fails with the old target); the ConPTY scenario compacts before turn 7 and
  not again on turn 8, on repeated runs.

#### T-037: Chat-first ConPTY acceptance, and the regressions it exposed
- **Status**: ✅ done | **Priority**: high | **Area**: tui/infrastructure
- **Desc**: The three Windows ConPTY scenarios now start on chat, reach tasks
  with `/tasks`, return with Esc, and quit with `/quit` or `q`; the TUI child
  is isolated through `HOME`/`USERPROFILE`, merging scenarios use a minimal
  Rust crate, and automatic compaction is checked by a bounded search.
  Updating them exposed two regressions, both fixed with failing-first tests:
  `FilesystemRepository` and `WorkingTreeRepository` reported a missing file
  as an I/O error, so every daemon task creating a file failed before its
  worker started; and a chat tab opened before the first connection never
  learned the daemon's context window, which silently disabled automatic
  compaction and the context gauge.
- **Acceptance passed**: all 3 ConPTY scenarios pass on repeated runs;
  adapter, daemon-level, and TUI connection tests fail without their fixes.

#### T-036: Warm the code index at daemon start
- **Status**: ✅ done (`9619443`) | **Priority**: medium | **Area**: application/daemon
- **Depends on**: T-035
- **Desc**: The daemon builds each distinct code graph in the background once
  startup has succeeded, and closes them at shutdown so a running parse stops
  between files and writes nothing.
- **Acceptance passed**: warm-up and close tests, a bootstrap test that the
  index is built without a query and closed after shutdown; a live daemon
  indexed this repository (306 files) about 2.8 s after listening in a debug
  build. Full finalize gate green (1162 tests).

#### T-035: Graph-projected worker context (ADR-0008)
- **Status**: ✅ done (`bd565e8`) | **Priority**: high | **Area**: application/agents/semantic
- **Depends on**: T-033
- **Desc**: Task workers receive a ≤16 KiB code map of their Rust targets —
  callers one level up, callees two down, match provenance, and quoted
  headers — that states what it could not cover and never fails a task.
  Worker creation waits at most 1 s for the index because the runtime builds
  behaviors inline in its dispatch loop.
- **Acceptance passed**: projection, worker-context, factory, and
  `definitions_in` tests; mutation checks on path normalization; full gate.

#### T-034: Serve the HTTP API to its own origin only
- **Status**: ✅ done (`81241f4`) | **Priority**: critical | **Area**: daemon/security
- **Desc**: Replaced permissive CORS with a guard refusing a non-loopback
  `Host` (DNS rebinding) or a foreign `Origin` (including preflight-free
  body-less POSTs) with 403; dropped `tower-http`.
- **Acceptance passed**: 17-case header table and a live-listener test that
  fails with the guard removed; full gate.

#### T-033: Syntactic code graph for chat turns (ADR-0007)
- **Status**: ✅ done (`273b393`) | **Priority**: high | **Area**: semantic/application
- **Desc**: `koteli-semantic` left quarantine as a pure tree-sitter crate;
  chat turns granted `read` get `find_symbol`, `find_references`, and
  `call_graph` with edge provenance.

#### T-032: Daemon-owned chat turns and task delegation (ADR-0005, ADR-0006)
- **Status**: ✅ done (`e0ad44b`, `59fdf54`, `673c812`) | **Priority**: high | **Area**: application/tui/cli
- **Desc**: CLI and TUI chat turns run in the daemon; `run_agent_task` was
  removed; turns granted write + bash delegate scoped coding tasks through
  `run_coding_task`.

#### T-031: Phase 12 compatibility release verification
- **Status**: ✅ done | **Priority**: high | **Area**: repository/docs/release
- **Depends on**: T-030
- **Desc**: Reconciled required/current documentation with the final package
  graph, generated the Cargo dependency artifact, consolidated every breaking
  Rust/wire/endpoint/config/session migration, added repository-wide Markdown
  link enforcement, named the installed CLI binary `koteli`, and established
  Criterion and release-binary baselines.
- **Acceptance passed**: 640 workspace tests across 32 suites, all-target
  checks, strict Clippy, release workspace build, dependency/source and
  generated-graph gates, repository-wide local-link validation, four benchmark
  groups, and three serial hermetic Windows ConPTY scenarios pass. The absence
  of a retained pre-refactor performance artifact is explicitly documented.

#### T-030: GUI isolation and semantic quarantine
- **Status**: ✅ done | **Priority**: high | **Area**: gui/semantic
- **Depends on**: T-028, T-029
- **Desc**: Extracted a GPUI-independent GUI model/action/effect reducer and
  fakeable daemon gateway; every task operation now reuses the active complete
  endpoint. Added bounded event forwarding/history/reasoning, shared text
  editing, stale-connect cancellation, and visible failure state. Added
  `koteli-semantic` to the workspace as non-publishable experimental contracts
  and replaced placeholder successes with explicit `NotImplemented` errors.
- **Acceptance passed**: An explicit-endpoint protocol test proves submission
  uses the selected connection; pure tests cover manual input, effects,
  bounded memory, disconnects, and real in-memory graph behavior. The phase
  passes 10 GUI tests, 6 semantic tests, 640 workspace tests across 32 suites,
  all-target checks, strict Clippy, dependency boundaries, formatting, and
  diff hygiene.

#### T-029: TUI reducer, services, and versioned persistence
- **Status**: ✅ done | **Priority**: high | **Area**: tui
- **Depends on**: T-005, T-028
- **Desc**: Added grouped connection/task/chat/session/overlay/shell/render
  state, a pure action/effect reducer seam, a bounded owned daemon service,
  abort-on-drop connection/compaction tasks, bounded retained PTY work,
  bounded 256-event/64-stream cross-package chat delivery, render-owned
  caches/geometry, immutable session/shell snapshots, and versioned
  transactional session/index/message/archive persistence. Removed the
  uncalled compaction and learning-log prototypes.
- **Acceptance passed**: Legacy fixtures preserve messages, usage, telemetry,
  compact head, overrides, compaction metadata, and raw archives; committed
  partial transactions replay and uncommitted stages clean up on Windows.
  Bounded channel saturation/closure, render boundaries, and immutable view
  inputs have direct coverage. The checkpoint passes 253 focused TUI and 624
  workspace tests across 26 suites, strict Clippy, all-target checks,
  dependency boundaries, formatting, and diff hygiene. Three explicitly run
  Windows ConPTY scenarios sign off reconnect/task/graph/chat/session,
  manual+automatic compaction, shell/resize/theme, cancellation,
  confirmation, interruption, and terminal restoration.
- **Follow-up**: GUI queue/history limits were completed by T-030.

#### T-028: Typed client and daemon endpoint discovery
- **Status**: ✅ done | **Priority**: high | **Area**: client/protocol/daemon
- **Depends on**: T-008, T-009
- **Desc**: Replaced port-only client state with a complete
  `DaemonEndpoint`, split private client connection/subscription/discovery
  responsibilities, made response/frame validation strict, added deterministic
  project/user/default discovery diagnostics, and made diagnostic endpoint
  records atomic and instance-safe with legacy reads.
- **Acceptance**: Direct tests cover non-default hosts, stale and malformed
  project/user records, legacy/future schemas, mismatched IDs and frame types,
  malformed/oversized frames, disconnects, unsubscribe ordering, and ordinary
  versus post-gap checkpoints. Migration and current-state docs are updated.
  The phase gate passes with 555 workspace tests, 274 focused
  client/daemon/TUI tests, strict Clippy, all-target and GUI checks, dependency
  boundaries, formatting, and diff hygiene.

#### T-027: CodeWorkerAgent refactor — validated behavior and repository tools
- **Status**: ✅ done | **Priority**: high | **Area**: agents
- **Depends on**: T-019, T-020, T-021, T-024
- **Desc**: Replaced the mixed-responsibility legacy mock worker with
  `CodeWorkerAgent`, an agent-owned `CodeBehaviorFactory`, and immutable
  validated `WorkerContext`. Provider/profile/cache/health and capability
  composition live in `koteli-application`; the shared loop remains in
  `koteli-core`.
- **Acceptance**: Direct tests cover task-shape validation, permission-specific
  context/tools, text and tool turns, provider failure, resource limits,
  deterministic telemetry/changes, and reliable multi-file child cleanup.
  Chat and worker execution both use the shared loop, and the full workspace
  phase gate passes.

### T-001 to T-026: foundation

#### T-001: Wire SubscriberRegistry to EventBus
- **Status**: ✅ done | **Priority**: high | **Area**: daemon
- **Depends on**: —
- **Desc**: Added `record_tx` broadcast channel to `EventBus` — `publish()` now sends
  full `EventRecord` on `record_tx` after storing in log. `SubscriberRegistry::spawn_fan_out()`
  subscribes to `subscribe_records()` and forwards all events to TCP subscriber channels.
- **Acceptance**: Opening a subscribe connection on a dedicated TCP
  socket yields events in real-time as tasks are submitted.
- **Phase 7 note**: This was the original implementation. It has been replaced
  by application-owned cursor streams that recover lag from retained history;
  `SubscriberRegistry`, `record_tx`, and `subscribe_records()` no longer exist.

#### T-002: Implement real cancel/retry in TCP handler
- **Status**: ✅ done | **Priority**: high | **Area**: daemon
- **Depends on**: —
- **Desc**: TCP and HTTP parse typed task IDs and call the shared application
  `TaskService`; retry creates a fresh pending identity from the original
  execution contract.
- **Acceptance**: `cancel_task` RPC sends `RuntimeCommand::CancelTask`
  and updates task state. `retry_task` clones the original task and
  re-submits with a fresh ID.

#### T-003: Event filtering in SubscriberRegistry
- **Status**: ✅ done | **Priority**: medium | **Area**: daemon
- **Depends on**: T-001
- **Desc**: `SubscribeFilter` (kind + value) is parsed from the
  subscribe request and stored. `spawn_fan_out()` evaluates
  `filter.matches(&record)` before forwarding — subscribers receive
  only events matching their filter.
- **Acceptance**: A subscriber with `SubscribeFilter { kind: "task", value: task_id }`
  receives only events related to that specific task.
- **Phase 7 note**: Filtering now converts once to application
  `EventStreamFilter`; connection-owned streams replaced the registry.

#### T-004: GUI build (gpui desktop app)
- **Status**: ✅ done | **Priority**: medium | **Area**: gui
- **Desc**: `cargo check -p koteli-gui --all-targets` passes on the current
  Windows toolchain. Phase 11 added pure model/reducer tests and a local-TCP
  active-endpoint gateway test; see T-030.
- **Acceptance**: The all-target compile gate and deterministic GUI behavior
  tests pass. Interactive platform launch coverage remains a release-matrix
  concern rather than an open package refactor.

#### T-005: CLI command stubs → real implementations
- **Status**: ✅ done | **Priority**: medium | **Area**: cli
- **Depends on**: —
- **Desc**: All CLI commands in `apps/cli/src/commands/` now have real implementations:
  - `gateway.rs` — fakeable local application and typed daemon adapters.
  - `task.rs` — one connected/self-contained submit, wait, filter, timeout,
    render, and failure path.
  - `trace.rs` — typed task subscription; text trace/log or NDJSON.
    `metrics` uses the status gateway.
  - `agent.rs` — typed list/kill. `inspect` is an explicit unsupported error
    because no RPC exists.
  - `config.rs` — strict `.koteli/koteli.toml` show/validate with API-key
    redaction and text/JSON output.
  - `status.rs` — typed running/queued/event/uptime status in text or JSON.
  - `start.rs` and `chat.rs` — application bootstrap with owned shutdown.
- **Phase 9 acceptance**: Parser/help snapshots, fake-gateway unit tests,
  config conformance, typed daemon error mapping, binary smoke tests, global
  text/JSON output, and stable exit statuses are implemented. See
  `docs/migrations/phase-12-compatibility-release.md`.

#### T-006: Dead code cleanup
- **Status**: ✅ done | **Priority**: low | **Area**: all
- **Desc**: All 14+ compiler warnings fixed. Removed `send_event`, `fan_out`,
  `JsonOutput`, `print_json`, `print_key_value`, `SummaryBuilder`, `running_count`,
  unused config fields, unused imports. `Mode::Submit` kept with `#[allow(dead_code)]`.
  `cmd_tx` param prefixed with `_`.

#### T-007: Real LLM integration for daemon
- **Status**: ✅ done | **Priority**: medium | **Area**: daemon
- **Depends on**: —
- **Desc**: Added `PROVIDER_PRESETS` (12 providers) with per-provider
  defaults, `resolve_api_key()` helper for env var fallback,
  native `AnthropicBackend`/`GeminiBackend` branches (renamed from Brain),
  and provider presets lookup in the catch-all path. Daemon now supports
  all 12 providers.
- **Acceptance**: `kotelid --llm-provider anthropic --llm-api-key $KEY`
  and all other 11 providers work with correct defaults and env vars.

#### T-008: HTTP-TCP parity for daemon features
- **Status**: ✅ done | **Priority**: medium | **Area**: daemon
- **Depends on**: T-002
- **Desc**: TCP and HTTP now call the same typed task/status services and return
  protocol DTOs. HTTP retains SSE, CORS, and the SPA dashboard as additional
  surfaces.
- **Acceptance**: Both TCP and HTTP paths produce identical behavior for
  `cancel_task`, `retry_task`, and `list_tasks`.

#### T-009: Scheduler — track running + completed tasks
- **Status**: ✅ done | **Priority**: low | **Area**: core
- **Depends on**: —
- **Desc**: `RuntimeHandle::snapshot()` returns an immutable coherent view of
  tasks and running agents. `DaemonApplication` exposes typed task/status
  services; controllers no longer receive task maps or scheduler locks.
- **Acceptance**: A `list_tasks` RPC returns all tasks across all states,
  not just queued ones.

#### T-010: Doc sync — project-structure + conversational-agent
- **Status**: ✅ done | **Priority**: low | **Area**: docs
- **Depends on**: —
- **Desc**: `docs/project-structure.md` updated to match current layout (fs_repo/ module dir,
  workspace deps cleanup, semantic crate). `docs/agents/conversational-agent.md` added
  with implementation-ready detail.

#### T-011: ContentStore — content-addressed blob layer
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: —
- **Desc**: Implement `ContentStore` trait + `FsContentStore`. Blake3-hash-keyed,
  flat `.blob` directory. Dedup: same content → same `BlobId` → one file on disk.
- **Acceptance**: `store_blob` / `load_blob` round-trips. Duplicate content creates one blob file.

#### T-012: TreeStore — immutable directory tree
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-011
- **Desc**: `TreeStore` maps `BTreeMap<Path, BlobId>` → content-addressed `TreeId`.
  `diff(a, b)` returns additions/modifications/deletions. Deterministic: same entries → same hash.
- **Acceptance**: `diff()` correctly identifies changes. Serialization is canonical.

#### T-013: SnapshotStore — atomic state transitions + rollback
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-012
- **Desc**: `snapshot(scope) → Id`, `apply(id)`, `commit(tree_id) → CommitId`, `rollback(id)`.
  All files written to temp first, then `rename()` atomically. Commit chain for navigation.
- **Acceptance**: `apply` is crash-safe. `rollback` fully restores. `commit` creates permanent ref.

#### T-014: Wire SnapshotStore into FilesystemRepository
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-013
- **Desc**: Replace in-memory `snapshots`/`commits` HashMaps with ContentStore+SnapshotStore.
  Make `rollback` real (currently `RollbackFailed` stub). `write_file` uses atomic temp+rename.
- **Acceptance**: `snapshot → write → rollback` restores original files exactly. Crash-safe writes.

#### T-015: Capability enforcement layer at Repository
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-014
- **Desc**: `CapabilityEnforcer` wraps a `Repository`. Checks `ResourcePattern` + `Action` on every
  read/write/delete before delegating. Wired into
  `TransactionalWorkflowDriver::complete_task`.
- **Acceptance**: Agent without `Write` on `src/**` is denied. Violations logged with agent+path.

#### T-016: Sandbox integration test
- **Status**: ✅ done | **Priority**: medium | **Area**: all
- **Depends on**: T-015
- **Desc**: Full flow: snapshot → apply changes → commit → rollback → verify files match original.
  Test capability deny, atomic-write crash safety, rollback correctness.
- **Acceptance**: `cargo test --workspace` green. Full end-to-end sandbox test passes.

#### T-017: Project isolation — remove build gates, dead crates, external deps at runtime
- **Status**: ✅ done | **Priority**: high | **Area**: all
- **Desc**: Removed `KOTELI_LIB_SEARCH_PATH` build gate (`crates/shared/build.rs`),
  removed `koteli-semantic` from workspace members, config file moved to
  `.koteli/koteli.toml` at project root (daemon + CLI), `CommandValidationPipeline`
  gracefully degrades when `cargo` is not on `$PATH`.
- **Acceptance**: `cargo build --workspace --exclude koteli-gui` succeeds without
  any env vars. `cargo test --workspace --exclude koteli-gui` passes.
  Daemon reads `.koteli/koteli.toml` from project root. CLI merges `.koteli/koteli.toml` with CLI args.

#### T-018: Docs — conversational agent architecture
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Depends on**: —
- **Desc**: Created `docs/agents/conversational-agent.md` (full architecture: Tool trait,
  ChatEvent stream, ChatConfig, ConversationalAgent loop, 7 built-in tools, 
  visibility levels, undo system). Created `docs/adr/0004-conversational-agent.md` (decisions).
  Updated glossary, INDEX, architecture.md, roadmap.md with new terms and entries.
- **Acceptance**: All docs are consistent. INDEX.md has entries for both new docs.
  Glossary defines Tool, ToolCall, ToolDef, ToolResult, ChatEvent, ChatConfig,
  Chat Session, ConfirmationRequest, ConversationalAgent, Conversation Turn.

#### T-019: Core types — Tool trait + ChatEvent + ChatConfig
- **Status**: ✅ done | **Priority**: high | **Area**: core
- **Depends on**: T-018
- **Desc**: Implemented `Tool` trait (`ToolDef`, `ToolCall`, `ToolResult`) in
  `crates/core/src/tool.rs`. Implemented `ChatConfig`, `ChatEvent`, `ChatResponse`,
  `ConversationalAgent` (full tool loop with destructive confirmation) in
  `crates/core/src/chat.rs`. `ChatBackend` trait with `tools: &[ToolDef]` param.
- **Acceptance**: ConversationalAgent handles multi-turn tool loops with
  confirmation gating for destructive tools.

#### T-020: Backend tool support — tools on Conversation
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-019
- **Desc**: Added `tools: Vec<ToolDef>` field to `Conversation`. Added
  `tool_calls: Vec<ToolCall>` field to `Response`. Provider backends
  render tools in native format and parse tool calls from responses.
- **Acceptance**: All 4 backends (mock, anthropic, gemini, openai-compat)
  compile and populate tool_calls correctly.

#### T-021: Non-destructive tools
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-020
- **Desc**: Implemented `search_files` (glob), `grep_code` (regex), `read_file` (tokio::fs).
  `builtin_tools()` factory in `chat_tools/mod.rs`.
- **Acceptance**: Each tool callable with expected args.

#### T-022: CLI chat command
- **Status**: ✅ done | **Priority**: high | **Area**: cli
- **Depends on**: T-021
- **Desc**: `apps/cli/src/commands/chat/` (then `chat.rs`) — stdin readline, ChatEvent stream renderer,
  inline tool call display, confirm prompt. Registered in mod.rs and main.rs with full arg parsing.
- **Acceptance**: `cargo run -p koteli-cli -- chat --provider mock` starts interactive session.

#### T-023: Destructive tools + undo
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-022
- **Desc**: `write_file` (with is_destructive flag, create_parents support), `run_command` (with timeout).
  `run_coding_task` deferred (requires chat-to-`CodeWorkerAgent` child submission). Undo: daemon turns
  keep their inverse changes in memory and `chat_agent.undo` applies them; the TUI's `/undo` takes back
  the last turn's files and transcript (2026-10-22, `.agents/plans/2026-10-22-chat-undo.md`).
- **Acceptance**: write_file writes content. run_command executes with timeout. Both marked is_destructive.

#### T-024: Full provider tool calling
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure
- **Depends on**: T-021
- **Desc**: Native `tool_use` for Anthropic, `functionCall` for Gemini, `tool_calls` for
  OpenAI-compat backends. `is_destructive` field on `ToolDef` for tool-level metadata.
- **Acceptance**: Each backend correctly renders tool defs and parses tool calls from API responses.

#### T-025: TUI chat mode
- **Status**: ✅ done | **Priority**: medium | **Area**: tui
- **Depends on**: T-022
- **Desc**: New `Mode::Chat` in `apps/tui/src/app/` (then `app.rs`). Conversation pane, input pane,
  collapsible tool log sidebar. Event routing for ChatEvent stream.
- **Acceptance**: Full TUI chat experience with expandable tool calls.

#### T-026: Doc sync — remaining aspirational docs (architecture, config, interaction, roadmap)
- **Status**: ✅ done | **Priority**: low | **Area**: docs
- **Depends on**: T-010
- **Desc**: Four docs still describe a planned system different from the current codebase:
  - **`docs/architecture/architecture.md`** — Rewrite from 3-layer hierarchy (Root→Lead→Worker) to
    actual daemon+TCP+HTTP+client architecture. Drop agent types that don't exist (Planner, Backend,
    Frontend, Reviewer, Tester). Describe EventBus, Runtime, Scheduler, Repository as they are.
  - **`docs/architecture/configuration.md`** — Replace deeply nested toml with current flat
    `.koteli/koteli.toml` (`[system]`, `[llm]`, `[server]`). Remove `KOTELI_LIB_SEARCH_PATH` reference
    (build gate was removed). Update validation examples to match current `DaemonConfig` struct.
  - **`docs/agents/interaction-model.md`** — Add TUI (`koteli`), TCP IPC, actual CLI command set.
    Remove Discord/Slack bot fantasy. Replace "System Runtime" diagram with actual
    daemon↔client topology. Update REST API paths to match actual `/api/` routes.
  - **`docs/vision/roadmap.md`** — Update checkbox statuses to match reality (Phase 1 mostly done,
    Phase 2 partially). Mark completed conversational agent items.
  - **`docs/INDEX.md`** — Update architecture.yaml and interaction-model.yaml entries.
  - **`docs/glossary.md`** — Update or note entries that reference aspirational concepts
    (Agent Hierarchy, Root Coordinator, etc.).
- **Acceptance**: A new developer reading these docs understands the actual current system:
  single daemon process, TCP IPC, HTTP dashboard, CLI/TUI/GUI clients, no PostgreSQL/NATS/queues.

### B-001 to B-008: former backlog items, each done by the task it names

#### B-001: CLI daemon disconnect reconnect
- **Status**: ✅ done (T-041) | **Priority**: low | **Area**: cli
- **Desc**: Reconnect up to three times, then a message naming the task.

#### B-002: OpenAPI spec for HTTP API
- **Status**: ✅ done (T-042) | **Priority**: low | **Area**: docs/daemon
- **Desc**: `apps/kotelid/web/openapi.json`, served at `/api/openapi.json`.

#### B-003: Daemon process lifecycle
- **Status**: ✅ done (T-043) | **Priority**: low | **Area**: daemon
- **Desc**: `--daemonize`, `/healthz`, SIGTERM; `daemon.json` is the PID
  record; shutdown deadlines already existed.

#### B-005: Update the ConPTY acceptance scenarios for a chat-first TUI
- **Status**: ✅ done (T-037) | **Priority**: medium | **Area**: tui/tests
- **Desc**: `terminal_acceptance` expected the task dashboard at startup.

#### B-008: Automatic compaction repeating before every turn
- **Status**: ✅ done (T-038) | **Priority**: medium | **Area**: tui
- **Desc**: Logged first as a TUI estimate running 30% below the daemon's;
  that was wrong — the estimate matches the context gauge. The real defect
  was automatic compaction cutting to the manual half-window target, which
  sits just under the lowest threshold, so it was due again on the next turn.

#### B-006: Code-graph tools for task workers
- **Status**: ✅ done (T-039) | **Priority**: low | **Area**: application/agents
- **Desc**: Offered to workers over their private overlay.

#### B-007: Authenticate daemon clients
- **Status**: ✅ done (T-040) | **Priority**: medium | **Area**: daemon/security
- **Desc**: Per-start client token; see ADR-0009.

#### B-004: Protocol versioning
- **Status**: ✅ done | **Priority**: low | **Area**: protocol/client
- **Desc**: `RequestEnvelope`, `ResponseEnvelope`, and `DaemonEndpoint` carry
  separate protocol/endpoint versions. Legacy version-less JSON decodes with
  version 0; future response and endpoint versions fail clearly.

## Cancelled

### I-050 Pre-release 0.2.0-rc.1

#### T-229: I-050 S3 — bump to 0.2.0-rc.1
- **Status**: ❌ cancelled | **Priority**: medium | **Area**: release
- **Desc**: `[workspace.package].version` is `0.2.0-rc.1` (`Cargo.lock` follows); `MIGRATION_RELEASE` is `Some("0.2")`, as the test asked; `[Unreleased]` became `## [0.2.0-rc.1] — 2026-11-24` under a fresh empty `[Unreleased]`, with a note that the Windows-only checks were not run and that binaries are macOS only; the runbook names the current version.
- **Cancelled** (2026-11-24): merged as #426, then undone the same day by the user's decision (no tag: important features are still to come); `dev` is `0.1.0` again and `MIGRATION_RELEASE` is `None`. Before that: the full gate passed on the bumped version (12 steps); `koteli-cli --version` prints `koteli-cli 0.2.0-rc.1`. UNVERIFIED for the rc (by the user's decision): the GUI build and `terminal_acceptance` on Windows. The tag is the user's call.
