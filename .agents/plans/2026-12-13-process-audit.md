# Process audit (I-098)

Status: closed 2026-12-14 by the user ("next") on its exit criteria, after
its review Slice (T-427); S1–S7 done, every finding as the user decided.

## Goal

The user's direction of 2026-12-06 left "the other unexplained processes"
for after I-091 ([agentic core reset](2026-12-06-agentic-core-reset.md#the-users-direction-2026-12-06)).
This audit lists what koteli runs that the user did not ask for: in each
default turn, around it, and in the daemon. It measures each one, sets it
beside the reference harnesses, and recommends keeping it, taking it off the
default path, or redesigning it. The user decides each; nothing is deleted
without asking, as the program's rules say.

## Method

- The code at `origin/dev` `c3c17ae6` (I-091 closed): what a daemon builds at
  start (`crates/application/src/daemon/bootstrap.rs`), what a turn adds
  (`daemon/chat.rs`, `start_turn`), the tool loop
  (`crates/core/src/tool_loop.rs`), and `bash`
  (`crates/infrastructure/src/tools/workspace_bash.rs`).
- One observed run: `kotelid` and `koteli-cli` built at that commit, in a
  scratch home, on a recording OpenAI-compatible stub that keeps every
  request whole and answers with one scripted tool call. Two turns on a small
  Rust crate (write a new file, then ask about it), then five on a local
  clone of this repository (1,131 files): what each request held, what was
  written under `~/.koteli`, and each call's time from the daemon's log.
- The kept parity runs under `~/.cache/koteli-parity`: 168 koteli runs (I-089
  to I-097), their 2,942 tool calls counted by name from each `kotelid.log`,
  and the 667 `bash` commands kept in their sessions.
- The user's `~/.koteli/runtime`: sizes per kind only, no content, as the
  reset plan's F6–F8 were read.
- The reference harnesses' docs, read 2026-12-13: opencode's tools and
  permissions pages, Claude Code's tools reference and permissions page, pi's
  README (0.73.1), and Codex's configuration reference (its first 40,000
  characters).

## Findings

Each finding has an id the checkpoint decides by. "Default" is a turn in auto
mode on a daemon with no `koteli.toml` changes.

### A. On the model's path

| # | Process | Measured | Reference harnesses | Recommendation |
|---|---|---|---|---|
| A1 | **The router** (`[router] mode = "advise"`, the default). Before each turn a keyword classifier reads the user's message and sends its verdict to the model as a user message: "Routing: new_task with targets src/math.rs (names src/math.rs and asks to write; scope project)". After a turn it routes to a task with targets, it posts the same line to the conversation, stored as a `user` message that later requests carry as history. A turn it scopes `ephemeral` has its messages left out of later requests once three newer user turns follow, and out of every compaction. | 219 routed turns in the 168 runs. It read P8's follow-up "also accept the shape names in upper case" as `answer`, scope `ephemeral` ([baseline](../../docs/quality/parity-baseline.md#kotelis-losses)), and the observed `BASH: true` as an ephemeral answer, so both leave the model's later context. | None of the four documents sending a verdict about the user's message to the model. | Off the default path: no route line, no notice, no ephemeral marking; `mode = "advise"` stays for a user who sets it until its removal is asked. |
| A2 | **The compiled context** (`chat_context`). A message that names a project file gets one more message, compiled from the Semantic World's facts about the file, the old project memory, recent events, and the delegated-task ledger, up to 16 KiB. | Observed, the whole block after a one-file turn: "function src/math.rs::double (block changed at v1 by chat …): commit passed — committed src/math.rs". The ledger and the project memory are written only by delegated tasks, which a default turn no longer starts. | None compiles such a block; each model reads files with its tools. | Off the default path. This is the user's point 2: the Semantic World does not work. |
| A3 | **The evidence note.** A `bash` command that looks like a check but is not the project's exact command gets a line added to its stderr: its result "is not kept as evidence; run `cargo test --workspace --quiet --no-fail-fast` exactly to keep it". | Observed on `cargo test 2>&1 \| tail -3`. It asks the model to change its command for koteli's bookkeeping. | None. | Remove the note; the command's own output stays. |
| A4 | **Tools no run used.** Every request offers 18 tools, 15,072 bytes of schemas: about 3,700 of the 4,081 tokens koteli estimates for a first request. | Of 2,942 calls: `find_references`, `call_graph`, `module_graph`, `data_analyze`, `describe_image`, none; `find_symbol`, 6; `world_why`, 15, in 8 runs of P18, P19, P23, and P25, each answered with an error that the file "names nothing the Semantic World tracks" or with the chat turn that last changed the file. Those seven are 5,797 bytes, about 1,450 tokens a request. Seven tools take 99% of calls: `bash` 701, `edit_file` 696, `read_file` 664, `grep_code` 364, `write_file` 201, `run_checks` 198, `search_files` 74. | pi offers 4 by default (`read`, `write`, `edit`, `bash`). opencode's are `read`, `glob`, `grep`, `edit`, `write`, `shell`, `webfetch`, `websearch`, and others, no code-graph tool. Claude Code has `LSP` only with a plugin and reads images with `Read`. None has a data or image-description tool. | Out of the default tool set: the four code-graph tools, `data_analyze`, `describe_image`, and `world_why`. The code graph itself stays for change agents' briefs (D3). |
| A5 | **The loop guards.** The third identical call in a row is refused unrun (`MAX_IDENTICAL_TOOL_CALLS`, 2); after 5 rounds whose calls all failed, refusals included, the turn ends with the stop notice as its answer (`MAX_FAILED_TOOL_ROUNDS`). | P11 run 3 and P12 run 2 of the baseline, and P27 on LM Studio in I-091 S1, ended this way with no answer, after the model repeated one read or search. | None documents either; opencode's permissions page says `doom_loop` is no longer a permission action. | Keep the refusal and its note; drop the stop, so a looping turn ends at its turn limit (50) or budget with what it found. The alternative is dropping both, the references' shape. |

### B. Commands and writes

| # | Process | Measured | Reference harnesses | Recommendation |
|---|---|---|---|---|
| B1 | **`bash` in a private copy.** Each call copies every file the workspace lists into a new temporary directory, runs the command there, then reads every file back and stages what changed into the turn's overlay. The copy has no `.git`, `target/`, or `node_modules/`; it has `.venv/` and `build/`. | On this repository `bash true` took 514–628 ms. `git` fails in every call ("not a git repository"): 30 of the 667 commands ran `git`, in 10 runs, and one model went on to probe `git rev-parse --is-inside-work-tree; ls -a .git`. Every `cargo` command starts cold: `cargo check -p koteli-shared` took 7.7 s twice through `bash`, and 6.7 s then 0.24 s run in the directory; 196 of the 667 commands ran `cargo`. The parity fixtures, small crates with no dependencies, never showed the cost. `npm test` would find no `node_modules`. | Each runs commands in the project directory, where `git`, the build output, and the installed packages are. | Redesign with B3: commands run in the project directory. |
| B2 | **`run_checks`' warm slot.** The project's checks build in a second checkout with its own `target/` and cargo home, so the turn's staged writes can be built. | 20 GB and 305 MB in two of the user's projects. The tool is used: 198 calls in 115 runs. | None keeps a second build; the model runs the project's commands. | With B3, `run_checks` runs in the project and the slot goes; existing slots are the user's to delete. |
| B3 | **Staged writes.** A turn's writes and commands go to an overlay committed to disk when the turn ends (D34); B1 and B2 exist so that commands see those writes. It serves `/undo` of a whole turn and a stop that keeps a turn's work (I-092). | Its cost is B1 and B2. | Each writes to the files as it goes: in I-092 S1 each kept the files it had written before a stop. How each undoes a turn was not read for this audit. | Design first, in an ADR: a write lands on disk as it is made, each file's earlier content kept so `/undo` restores it. The user decides before any build. |

### C. Kept on disk around each turn

| # | Process | Measured | Reference harnesses | Recommendation |
|---|---|---|---|---|
| C1 | **World records.** Each commit advances the Semantic World (`world.jsonl`, `entities.json`, `evidence.jsonl`), and at start the daemon observes every file it holds entities for. | On a default turn only A2 and `world_why` (A4) read them, besides the old pipeline (D1). | None. | Stop writing them on the default path once A2 and A4 go. |
| C2 | **koteli's content store** (`store/`: blobs, trees, `commits.jsonl`) beside git, and the undo journal. | 4 blobs, 2 trees, and a commit for one written file; 17 MB in one of the user's projects. | — | Decided with B3's design. |
| C3 | **The event journal and session records.** | 27 MB of events in one of the user's projects; 8,099 bytes of session record for a one-call turn, 5,070 of them a context manifest. | — | Keep: re-attaching and the clients read them. |
| C4 | **`agent-graph.json`**, the node graph the clients draw. | 5.2 MB in one of the user's projects. | — | Keep. |

### D. At start and in the background

| # | Process | Measured | Reference harnesses | Recommendation |
|---|---|---|---|---|
| D1 | **The old pipeline**, built at every start though off by default since I-091 S3: the task runtime and scheduler (5 workers), the workflow driver at the `causal` consistency level, the validation and review pipelines, the behavior factory with 4 agent profiles, checkpoints and the resume at start, the coding-task pipeline with its spend limits, the plan log, and the project memory store. | Runs nothing unless `[subagents] run_coding_task = true`. | None. | Built only under `run_coding_task = true`; its removal asked separately. |
| D2 | **The node identity**: an Ed25519 key in `~/.koteli/node.key`, written at first start, for signed grants and peers. | Used only by `koteli-cli peer` and grants. | None. | Made when a peer is first paired, not at start. |
| D3 | **The code graph index**, built at start. | 1.7 s on this repository; a 12 MB cache in one of the user's projects. Read by A4's tools and by change agents' briefs (their code map). | Claude Code's `LSP`, with a plugin. | Keep, for the briefs. |
| D4 | **The HTTP dashboard and metrics** on `127.0.0.1:42138`, and the `koteli.toml` and `agents.toml` templates written at first start. | — | opencode's `serve`. | Keep. |

## The checkpoint

The user decides each finding: keep it, take it off the default path (a key
keeps it for a user who sets it), or redesign it. The recommendations above
are the proposal. Deleting anything is asked separately.

Held 2026-12-13, the user: "all as recommended". Each finding goes as its
Recommendation column says: A1 and A2 off the default path, A3 removed, A4's
seven tools out of the default set, A5's stop dropped and its refusal kept;
B1–B3 redesigned through an ADR (S3) the user reads before S4 builds it, B2
with them, and C2 decided by that design; C1 not written on the default
path; D1 built only under `[subagents] run_coding_task = true`; D2 made at a
peer's first pairing; C3, C4, D3, and D4 kept. The slices below stand as
proposed.

## Slices after the checkpoint (proposed)

Built as the checkpoint decides; a finding kept drops out of its slice.

| Slice | Findings | Observable acceptance |
|---|---|---|
| S2 | A1–A5 | On the fixture model, linked: a default turn's request holds no route line, no compiled context, and no evidence note; the tools removed are not offered; a turn whose calls keep failing ends at its limit with an answer. P1's first request measured smaller. |
| S3 | B1–B3, design | P30 added (a change and its tests in a project with dependencies, under git: fix, test, then say what git shows changed), run on six harnesses; an ADR for writes on disk as made, with `/undo` and a stop's kept work. |
| S4 | B1–B3, build | As the ADR decides: `git` and a warm `cargo` work in `bash`; `run_checks` builds in the project; `/undo` and a stopped turn's kept work still pass their linked tests. |
| S5 | C1, D1, D2 | A default daemon writes no world records, builds no task runtime, and makes no node key; with `run_coding_task = true` the old pipeline runs as before. |
| S6 | live | LM Studio and Kilo: P1–P10 and P30 against the baseline, the greenfield prompt, a re-attach. |
| S7 | review | review-change over the whole Initiative. |

## Progress log

- 2026-12-13 — the user asked for the audit ("go ahead with the audit of
  unexplained processes") once I-091 closed; S1 (T-420) done: the findings
  above. Next: the user decides each finding.
- 2026-12-13 — S1's checkpoint: the user, "all as recommended". Next: S2,
  the model's path (A1–A5), in its own task.
- 2026-12-13 — S2 (T-421) done. The user decided its open choices, each as
  recommended: `[router] mode` defaults to `off` with a migration guide;
  the compiled context and `world_why` come back under `[subagents]
  run_coding_task = true`, the other six tools by name in a new `[tools]
  extra`; the stop is dropped for turns and agents alike. A5's "turn limit
  (50)" above was wrong: a turn's limit is 250 model calls (50, then 4
  automatic continuations), an agent's 50. P1's first request: 15,885 bytes
  and 18 tools before, 10,168 and 11 after. Next: S3, the design of
  commands and writes in the project.
- 2026-12-13 — S3 (T-422) done: P30 added (the runner's `prebuild` and
  `uncommitted`; project `orders`) and run on six harnesses on LM Studio:
  the five reference harnesses PASS, koteli PARTIAL on `git status` ("not a
  git repository"). ADR-0025 proposes B1–B3 and C2: commands and writes in
  the project, `/undo` from git snapshots kept outside it (opencode's and
  Kilo's shape), a stop and a crash keeping what is on disk. Next: the
  user decides ADR-0025's six Decisions; S4 builds what they accept.
- 2026-12-13 — the user accepted ADR-0025's six Decisions as proposed
  ("yes"), with its security-boundary, persisted-format, and configuration
  changes. Next: S4 builds it, in its own task.
- 2026-12-14 — S4 starts (T-423). The user decided its open choices, each
  as recommended: with `[subagents] run_coding_task = true` chat turns keep
  today's staged path; undo records stay format 1, rewritten after each
  write so a killed daemon's turn can be undone; S4 split into S4
  (commands and writes in the project, `/undo` from snapshots) and S4b
  (`run_checks` in the project, the hidden-path check, the `host` rename
  with `oci` writing in place, the migration guide).
- 2026-12-14 — S4 done (T-423): a default turn's `bash` runs in the project
  and its writes land as made; `/undo` from the file tools' earlier contents
  and git snapshots around each command, its record written after each
  write; a killed daemon's turn undone after the restart; an agent's
  command outside its files put back. Linked on the fixture model; gate
  passed. Next: S4b (`run_checks` in the project, the hidden-path check,
  the `host` rename with `oci` in place, the migration guide).
- 2026-12-14 — S4b starts (T-424), with the snapshot cap ADR-0025's
  Consequences gave S4 and S4 left out.
- 2026-12-14 — S4b done (T-424): `host`, `oci` in place, `run_checks` where
  `bash` runs, the hidden-path check, and the snapshot cap (19.8 s and
  1,024 MiB for one 1 GiB file before; 0.15 s and 112 KiB after).
- 2026-12-14 — S5 starts (T-425): the old pipeline, the world, and the node
  key only under `run_coding_task = true` or a peer's first pairing.
- 2026-12-14 — S5 done (T-425): a default daemon builds no task runtime,
  keeps no world or project memory, and makes its node key at a peer's
  first pairing; with `run_coding_task = true` as before.
- 2026-12-14 — S6 starts (T-426): P1–P10, P12, P30 and a re-attach, live on
  LM Studio and Kilo, against the 2026-12-07 baseline.
- 2026-12-14 — S6 done (T-426): P1–P10 and P30 passed on both models;
  LM Studio took half the baseline's time and 59% of its tokens, Kilo half
  its tokens and 2.6 times its time, the gateway's; P30 named the user's
  edit from `git status` on both; P12 PARTIAL and FAIL at the limit on LM
  Studio, PARTIAL and PASS on Kilo; the re-attach followed the turn on both.
  Next: S7, review-change over the Initiative.
- 2026-12-14 — S7 starts (T-427): review-change over `d7d2a316..0b4b1a7e`.
- 2026-12-14 — S7 done (T-427): four verified findings, each fixed as the
  user chose: an agent's command in place no longer puts back a user's
  save (F1); a default daemon's `/undo` writes the working tree, copying
  nothing into the content store (F2); `/undo` names what it could not take
  back (F3, Decision 3's last limit); a turn's end prunes old snapshot
  objects (F4). Next: close I-098.
- 2026-12-14 — I-098 closed by the user ("next") on its exit criteria:
  each finding carries the user's decision and each decided change is
  built and linked; P1–P10 and P30 pass on both models, Kilo's time against
  the baseline read as the gateway's; the review's four findings fixed.
  Removing what left the default path stays asked separately.
