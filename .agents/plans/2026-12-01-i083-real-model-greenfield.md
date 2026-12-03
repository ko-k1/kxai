# I-083 A real model builds a new tool from one sentence

Status: agreed — 2026-12-01

## Goal

The user's own prompt, "create some useful cli for linux terminal qol", in an
empty, non-git directory, ends with a tool that builds and runs, on LM Studio
(qwen3.6-35b-a3b) and on Kilo `nvidia/nemotron-3.5-super-vl:free`, with the
model the user picked doing the work. Judged by the result (it builds, it
runs, the files the request named exist), not by whether the system's
records agree.

## Evidence (live runs of 2026-12-01)

Scratch homes, the real `kotelid` and `koteli-cli` built from `d913eed4`.

| Run | Outcome |
|---|---|
| The user's TUI run (their records) | chat on Kilo through the `architect` profile; both workers on `mock-backend`, 0 tokens; `files_written` failed; nothing built |
| LM Studio, the prompt, empty dir | 28 min, cancelled, **no file**; each new crate split into per-file children |
| Kilo, placeholder key | 3 Rust tasks with target `jump` (a directory without `/`), every write refused until Budget; then a Python CLI that works, README example wrong |
| Kilo, the user's key | 5 tasks; every `Cargo.toml` child fails "no targets specified in the manifest"; combined child fails clippy, its retry fails Budget with 0 tool calls; the 5th task merges a working minimal notes CLI after 22 min; exit 5 |
| LM Studio, per feature | Q&A, single-file worker, world records pass; multi-file AO drops the named new file `src/stats.rs`; the chat states a world fact that is false; failures teach the project memory nothing |

## Root causes and slices

| Slice | Root cause (where) | Fix |
|---|---|---|
| S1 | R1: a turn on a `model_profile` (TUI profile pick) delegates with no profile and no model, so workers resolve the daemon's startup backend, `mock` (`daemon/chat.rs` turn start, `factory.rs` `resolve_attempt_backend`) | the turn's `model_profile` travels with the delegation as a new optional `Task.model_profile`, inherited by children and retries; a worker answers on that profile's backend while its permissions stay the worker's |
| S1 | R2: AO groups targets only by Rust call edges; a manifest has none and a new file has none, so a new crate splits into children that cannot build alone (`core/src/task_policy.rs` `target_groups`) | a build manifest target (`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, `pom.xml`, `build.gradle(.kts)`) joins every target under its directory into one group |
| S2 | R3: the router keeps only existing files as targets and delegates without a model call (`application/src/router.rs` `scan`) | in a change request, a path-shaped word (a `/`, a file extension, no `://`) that does not exist yet and the path policy lets a task write is a target |
| S2 | R4: a target written without its trailing `/` grants one file; refusals do not say what is writable (`chat_tools/coding_task.rs` `normalize_target`, `agents/src/repository_tools.rs` `refuse_unwritable`) | an extensionless target that is not an existing file grants that path and its directory; the refusal lists the task's writable paths (up to 8) |
| S3 | R5 (corrected 2026-12-01 from live run G): the factory already refuses a retry the budget cannot cover (`retry refused: … left=41456 cheapest=158544`); the real limit is that one greenfield attempt on nemotron costs 98–158k of the task's 200 000 tokens for all attempts (`TASK_MAX_TOKENS`), so no retry ever fits, and the report says "Budget", which the chat model read as the cause | **needs the user's decision** (see progress log): per-attempt budget, a larger total, cheaper attempts, or only a clearer report |
| S4 | R6: `login kilo` without a key succeeds, then every model is refused "API key required" (`presets.rs` `provider_needs_api_key`: an unknown provider needs a key) | a provider logged in with a base URL and no key is keyless: calls go without `Authorization` |
| S4 | R7: `login lm-studio --base-url http://host:1234` (no `/v1`) is stored as is; `models` then shows "no models known" with no error | `login` of an OpenAI-compatible provider whose URL has no path stores `<url>/v1` and says so |

## Scope

- In: `crates/shared/src/task.rs`, `crates/core/src/task_policy.rs`,
  `crates/application/src/{router.rs, agent/factory.rs, daemon/chat.rs,
  daemon/chat/coding_task.rs, chat_tools/coding_task.rs, provider_login.rs}`,
  `crates/agents/src/repository_tools.rs`,
  `crates/infrastructure/src/model/provider/{presets.rs, credential_store.rs}`,
  their tests, `apps/cli/tests/end_to_end/` linked tests, the owning `docs/`
  pages (adaptive orchestration, interaction routing, configuration),
  `CHANGELOG.md`, `dev/now.md`.
- Out (found, deferred unless the user pulls them in): the project memory
  keeping failures; the chat stating a task's request as what happened
  (world answer); child tasks shown Merged when their parent failed and
  nothing reached disk; `--yes` answering a worker's question with
  "approved"; exit 5 when a later task of the turn merged; checks for
  non-Cargo projects (Python merged unrun); clippy warnings failing a new
  project; `[default]` in `agents.toml` not choosing auto mode's model.

## Behavior and compatibility

- Persisted: `Task.model_profile: Option<String>`, `#[serde(default,
  skip_serializing_if = "Option::is_none")]`; older records read as `None`;
  an older daemon ignores the field (`Task` has no `deny_unknown_fields`;
  checked 2026-12-01). Same shape as F21's `Task.model`, which children and
  retries already inherit.
- Plans: a task naming a manifest and sources in its directory runs Single
  (`reasons=a build manifest and the sources it builds`); no other split
  changes.
- Router: a change naming a new path delegates with it as a target.
- Credentials: a keyless login sends no `Authorization` header to that
  provider; a login with a key is unchanged.
- CLI: `login` may store a URL with `/v1` appended and prints that it did.

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| a delegation from a turn on profile P runs its workers on P's backend | linked (`end_to_end`, stub model behind a profile) | the task's attempt names P's model / fails today with `mock-backend` |
| `[td/Cargo.toml, td/src/main.rs]` plans Single; `[src/a.rs, tests/b.rs]` with no edges still splits | unit (`task_policy`) | both assertions; the first fails today |
| a new crate delegated on the stub merges and builds | linked | `cargo build` in the scratch project passes / fails today |
| "create src/stats.rs and …" routes with `src/stats.rs` as a target | unit (`router`) | fails today |
| target `jump` lets a worker write `jump/Cargo.toml`; the refusal of `x/y.rs` names the writable paths | unit (`repository_tools`, `coding_task`) | both fail today |
| an attempt that leaves no budget is not retried and its failure names the failed check | unit (`factory`) + linked | fails today with a 0-call retry |
| `login kilo --base-url …` with no key lets `ask --model kilo/…` reach the stub with no `Authorization` | linked (stub records headers) | fails today with "API key required" |
| `login lm-studio --base-url http://h:1234` stores `http://h:1234/v1` | unit (`provider_login`) | fails today |

## Verification

Focused `cargo test -p` per crate, the linked suite, then the gate
(`python .agents/skills/verify-change/scripts/gate.py`). Then, per slice, the
live outcome runs that found the defects, judged by the result: the user's
prompt in an empty dir on LM Studio and on Kilo nemotron (the CLI is built
and run by hand), and the multi-file AO run with its hidden test and the
named file present. Model quality stays UNVERIFIED beyond those runs.

## Risks and rollback

- Manifest grouping makes some multi-crate tasks Single (one worker, more
  context): acceptable, the split could not build. Reverting is one
  function.
- New-path routing could take a stray `a/b.c` word as a target: limited to
  change requests, path policy, and the 8-target cap.
- Keyless login: a provider that needs a key fails at its first call with
  its own 401 instead of at login.

## Approvals needed

- Persisted schema: `Task.model_profile` (S1).
- Security boundary: write scope widened for an extensionless target to its
  directory (S2); keyless provider calls (S4).
- A new Initiative in `dev/now.md` (I-083), replacing None.

## Progress log

- 2026-12-01 — drafted from the live runs above; waiting for agreement.
- 2026-12-01 — agreed by the user ("approve"), with `Task.model_profile` and
  both security-boundary changes.
- 2026-12-01 — S1 done (`3471e5db`): `Task.model_profile` carries a picked
  profile to delegated work; a build manifest joins its package. Unit tests
  seen failing first (`"offline"` for `"architect-model"`; the manifest a
  group of its own); linked tests seen failing under sabotage
  (`RetryExhausted`/`files_written`; `Failed`); gate passed, 12 steps. Live
  on Kilo nemotron, the user's prompt in an empty dir (run G): both
  delegations ran as one task, `Cargo.toml` + `src/` on one worker (before:
  split per file in 5/5 tasks). Still no tool on disk: task 1 failed
  TypeCheck/Lint/SourcePolicy/Tests (one unused import under `-D warnings`)
  with no retry (hard checks); task 2 failed Criteria, then its retry was
  refused for budget (158 544 of 200 000 spent). LM Studio could not load
  qwen3.6-35b (llama-server SIGABRT, also on a direct request): the LM
  Studio run is UNVERIFIED until the host loads the model.
- 2026-12-01 — S3 as planned already exists (the factory refuses a retry
  the budget cannot cover). Stopped S3; the changed decision goes to the
  user: how a greenfield task gets a second attempt.
- 2026-12-01 — the user chose A (each attempt gets the whole token budget),
  "yes" to retryable warnings on a new project, and S2/S4 meanwhile.
- 2026-12-02 — S3 done (`af68a52c`). On "warnings": Lint is already soft;
  run G's task 1 ended for hard TypeCheck and SourcePolicy failures, and its
  TypeCheck message showed only a warning because `failure_message` kept the
  first lines, warnings before errors. Fixed that (`ab484388`). Whether a
  failed hard check (a compile error) may be retried is a separate design
  question, left for the user.
- 2026-12-02 — S2 done: R3 (`ac30675a`) and R4 (`3a5a9471`). R4 narrower
  than planned: a new extensionless target becomes the directory only when
  its description names paths under it, instead of granting file and
  directory (two targets would split into two workers); a script `jump`
  stays a file.
- 2026-12-02 — S4 done: R6 and R7, held by unit tests and a linked test
  seen failing under sabotage with the live error. Gate steps 1–10 passed;
  step 11 caught done tasks under Active, fixed. Gate: `gate passed: 12
  steps` (`8be964e5`).
- 2026-12-02 — live run H (Kilo nemotron, the user's prompt, empty dir,
  all of S1–S4): each delegation ran as one task on one worker with
  `Cargo.toml`, `src/lib.rs`, `src/main.rs`, `README.md`; retries now run
  (up to 4 attempts). Still no tool on disk after 6 delegations in 35 min:
  the model's own failures (clippy nits such as `io::Error::other`, its
  tests failing, criteria naming tests it never wrote), one retry refused
  by the time budget (118 s left, 130 s needed), and three attempts that
  each spent 210–213k tokens, over the 200 000 per attempt. LM Studio still
  cannot load any model (llama-server SIGABRT): UNVERIFIED there. Exit
  criteria not met; next decisions are the user's (per-attempt token size,
  cheaper attempts, hard-check retries, clippy strictness on new projects).
- 2026-12-02 — the user chose cheaper attempts, and yes to: no clippy
  failure on a new project, a compile error retried, no `test:` criteria
  for code that does not exist yet. Added S5 and S6. Measured in run H
  (task `01a2323c`, 14 calls, 213k tokens): each call re-sends the whole
  conversation (5.6k → 19.7k input); the four files `write_file` wrote in
  call 1 (~5k tokens) ride in all 13 later calls (~60k), and reads an
  edit made stale stay too. The worker already stubs superseded reads
  (I-029, `worker/superseded.rs`).
  - S5: from the turn after, a `write_file` call's `content` is sent as a
    stub naming its path and lines; a `read_file` result whose file a later
    successful write or edit changed is sent as a stub. Unit tests on the
    message rewrite; live tokens per attempt compared with run H.
  - S6: a compile error (TypeCheck) fails softly, so the task retries with
    it; on a project whose root manifest the task creates, Lint runs
    without `-D warnings`; a delegation whose targets are all new turns
    `test:` criteria into plain ones (unchecked), saying so.
- 2026-12-02 — S5 (`0e882b4e`) and S6 (`c483e8c2`) done, each unit test
  seen failing first or under sabotage; a step of a split task keeps a
  compile error fatal (the orchestration benchmark showed a wasted retry
  otherwise). Gate: `gate passed: 12 steps`.
- 2026-12-02 — live run I (Kilo nemotron, the user's prompt, empty dir,
  S1–S6): one delegation (`Cargo.toml`, `src/main.rs`, `README.md`) merged
  on its first attempt in ~3 min with 142 217 tokens; `ask` exit 0. Built
  and run by hand: `qol` (clap) — `pass` and `pass 24 --no-symbols` print
  passwords of that length and charset, `timer 2` counts down 2.006 s,
  `todo add/list/done/rm` keep a Markdown list in the XDG data dir and a
  missing id exits 1; `update` is a read-only upgrade check that says
  "unsupported distro ID: archarm" here; `pass 0` prints an empty line.
  `ip` and `weather` not run (they call outside web services). How much
  S5 saved in this run is UNVERIFIED (its log line is debug level). LM
  Studio still could not load any model: the LM Studio half of the exit
  criteria is UNVERIFIED.
- 2026-12-02 — live run J (LM Studio `minicpm5-2b`, the user's prompt,
  S1–S6, `ask --yes --root proj --timeout 2700`): only this 2B model loaded
  (the 35B and 20B models still end in llama-server SIGABRT or
  `terminated`). Its setup was wrong: the daemon was started in the parent
  of `proj`, with the scratch `HOME` inside that root, so the turn ran in a
  subdirectory and every target got the `proj/` prefix (as designed for a
  turn in a subdirectory). Not the user's empty-directory case; rerun as K.
  No tool: `proj` held two empty files, `.cargo` and `.git`; the turn
  started its 8 coding tasks, then spent the rest of the 2700 s on 39
  refused `run_coding_task` calls and was cancelled (exit 3). The model sent
  "explore the workspace" as coding tasks and leaked tool-call syntax into
  targets. Found in koteli, independent of the setup:
  - F27: a `.git` below the project root is writable: target `proj/.git`
    merged an empty `.git` file, so git in `proj` fails (`invalid gitfile
    format`); the agent-ignore policy refuses `.git` only as a path's first
    component, so a nested repository's `.git/hooks` is writable too.
  - F28: a turn whose every call is refused keeps calling until its timeout.
  The user agreed (2026-12-02, "yes") to record these and fix them as S7,
  F27 first. (A nested `proj/proj` target and a worker reading koteli's
  runtime directories, first noted here, came from the setup.)
- 2026-12-02 — live run K (LM Studio `minicpm5-2b`, the user's prompt, the
  daemon started in the empty non-git `proj` with `HOME` outside it, on the
  binaries before F27 and F28): cancelled at 2700 s (exit 3) after 34
  `run_coding_task` calls; 8 tasks, 3 of them timed out at 600 s. No tool:
  the merged files were `.Cargo.toml` and `.src/main.rs` (the model's
  dot-prefixed targets, so no root manifest and TypeCheck skipped), and
  `main.rs` uses `Command` without importing it. The 2B model cannot do the
  task; the LM Studio half of the exit criteria stays UNVERIFIED until a
  capable model loads there.
- 2026-12-02 — S7 done (T-358): F27 (`4eaa7054`) a `.git` path part at any
  depth is reserved by the agent-ignore policy and refused as a
  `run_coding_task` target; F28 (`ad75d2ec`) a chat turn stops after 5 model
  turns in a row whose calls all failed, answering with the last error. Each
  test seen failing first (the reset test under sabotage). Live on the stub:
  `TARGETS: sub/.git` refused before any worker with no `sub/.git` made, a
  control target merged; a chat that kept delegating `.git` stopped after 5
  refused calls with the stop message, `ask` exit 0. Gate: `gate passed: 12
  steps`. UNVERIFIED live: a worker's write into a nested `.git` (the stub
  writes only its targets; covered by the policy's unit test).
- 2026-12-02 — LM Studio's large models load: their SIGABRT came from the
  default context (262 144 for the 35B); loaded through `POST
  /api/v1/models/load` with `context_length` 65 536 (35B) or 32 768 (20B),
  they answer.
- 2026-12-02 — live run L (LM Studio `qwen3.6-35b-a3b-uncensored-hauhaucs-aggressive`
  at 64k context, the user's prompt, the daemon in an empty non-git dir,
  `HOME` outside it, S1–S7): 28 min, `ask` exit 5. The model chose `clipq`,
  a clipboard manager, as a crate in `clipq/` (`Cargo.toml` with clap,
  arboard, serde, serde_json, dirs; a 281-line `src/main.rs`). Built by
  hand it fails on one error, `src/main.rs:112` `m = i` (`i32` from
  `usize`). Tasks: `clipq/` timed out at 600 s; `clipq/Cargo.toml` and
  `clipq/src/main.rs` merged PARTIAL with TypeCheck, Lint, and Tests
  skipped; two later "build it" tasks failed Budget (a worker called
  `call_graph` 12 times). The chat's answer described a finished tool.
  Found in koteli:
  - F30: a Cargo project below the root gets no checks: validation runs
    cargo only on a root `Cargo.toml` (`validation.rs`, "no Cargo.toml: not
    a Rust workspace"), so code that does not compile merges. The Kilo run I
    put its manifest at the root, which is why its checks ran.
  - F31: a whole-project task on a local model ends at the 600 s task
    timeout before it writes.
- 2026-12-02 — S8 (T-359): F30 fixed (`fix(infrastructure): a crate below
  the project root is checked`): with no root `Cargo.toml`, TypeCheck, Lint,
  Tests, and `check_change` build the manifest nearest above the changed
  files with `--manifest-path`; a change creating that manifest is linted
  without `-D warnings`; a change spanning several such crates still skips.
  Three tests seen failing under sabotage, one of them real cargo on
  run L's `i32`/`usize` error. Gate: `gate passed: 12 steps`.
- 2026-12-02 — live run M (LM Studio 35B, 64k, S1–S8): the crate went to
  `termqol/`; TypeCheck ran on it (the F30 fix live) but failed "required
  cargo executable is not available on PATH": the scratch `HOME` hid rustup
  (setup error; the live-check skill's gotcha). Not counted.
- 2026-12-02 — live run N (the same, `RUSTUP_HOME` and `CARGO_HOME` set):
  cancelled at 2700 s (exit 3). The crate went to the root this time:
  `Cargo.toml` + `src/` timed out at 600 s after 6 successful writes in
  9 min (nothing kept); `Cargo.toml` + `src/main.rs` failed Budget at 204k
  (14 edits, 5 `check_change`, writes to new `src/*.rs` refused as out of
  scope); `Cargo.toml` alone failed all three checks (no target) and its
  retry Budget; `src/main.rs` alone merged unchecked (no manifest
  anywhere); a last `src/main.rs` task was cut by the turn's timeout while
  its worker rewrote `std::process::Command` calls that SourcePolicy
  refuses. On disk: `src/main.rs` only. Found:
  - F31: the fixed 600 s task limit (`TASK_MAX_DURATION`) and 200 000
    tokens do not fit one whole-crate attempt on a local model, and work
    written before the limit is discarded.
  - F32: SourcePolicy refuses `std::process::Command` in every project, so
    a terminal tool that runs commands (df, git) cannot be written.
- 2026-12-02 — live run O (LM Studio 20B `internvl3_5-gpt-oss-20b-a4b-preview`,
  32k): in 9 s the chat asked for more context and delegated nothing
  (exit 0, no files).
- 2026-12-02 — the user's choices on F31 and F32: a longer limit for local
  providers, and processes allowed in user projects.
- 2026-12-02 — S9 (T-360) built: F32 (`bfbda886`) SourcePolicy no longer
  refuses `std::process::Command` (`unsafe {` and the API-key names stay);
  F31 a turn whose answering provider is `lm-studio` or `ollama`
  (`provider_runs_locally`, carried as `ResolvedChatBackend::local` and
  `DelegatingTurn::local_model`) delegates with 1800 s and 600 000 tokens,
  and the turn waits that much longer; a cloud provider keeps 600 s and
  200 000. Each test seen failing first or under sabotage. Gate: `gate
  passed: 12 steps`. The live rerun is UNVERIFIED: LM Studio then refused
  to load any model (35B "Failed to load model", 20B SIGABRT, at 64k and 32k
  contexts that loaded earlier the same day).
- 2026-12-03 — LM Studio loads models again, but only at smaller contexts:
  the 35B aborts at 64k and loads at 32k; the 20B loads at 32k.
- 2026-12-03 — live run P (20B, 32k, S8+S9 and #598): the chat answered
  with a plan and "please confirm" in 24 s, no tool call, no files (exit 0),
  as run O. A direct request to LM Studio with one `write_file` tool
  returned the call as JSON text in `content` and `tool_calls: []`: this
  model and its template make no tool calls, so the 20B cannot meet the
  exit criterion through any client. Not a koteli defect.
- 2026-12-03 — live run Q (35B, 32k, S8+S9 and #598): cancelled at 3600 s
  (exit 3), no files. `Cargo.toml` + `src/main.rs` + `README.md` and then
  `Cargo.toml` + `src/main.rs` each failed Budget at 600 000 tokens (the F31
  limit in effect): the worker wrote an 824-line `main.rs`, `check_change`
  refused its `unsafe` (`libc::sysconf`), and it then called
  `read_file {"path":"src/main.rs"}` 58 and 50 times, never with the
  `offset=201` the result's footer names. The stall watch saw it at turn 8
  ("the same read_file call 3 times") and logged "no stronger tier, so it
  runs on". `Cargo.toml` alone then failed TypeCheck, Lint, and Tests
  twice ("can't find bin `termtools`": the worker may not write
  `src/main.rs`); a last task was cut by the turn's timeout. Found:
  - F33: a stall with no stronger tier runs on to the budget (I-075 S2's
    choice); live, 50 identical reads spent 480 000 tokens after the stall
    was seen.
  - F34: a task whose only target is a new `Cargo.toml` cannot pass its
    checks (no target source exists, and the worker may not write one), yet
    the chat delegates it and it is retried.
  - F35: a task that failed on Budget reports "Usage: … 0 tokens" though it
    spent 606 672.
- 2026-12-03 — the user's choices: F33 warn the stalled worker once, naming
  what it repeats, and end the attempt at the next stall; F34 add the
  crate's entry file to a task that creates a `Cargo.toml` without one.
  S9 (T-360) done; S10 (T-361) starts with F33.
- 2026-12-03 — live run R (35B, 32k, S10): cancelled at 3600 s (exit 3).
  A whole-crate task (`Cargo.toml`, `src/`) failed Budget at 600 000 and
  reported "609140 tokens" (F35 seen live); a skeleton task merged; a
  coordinated `src/cd.rs` + `src/main.rs` failed Budget at 300 000; a last
  `src/cd.rs` task was cut by the turn's timeout. No worker stalled and no
  task targeted `Cargo.toml` alone (F33, F34 UNVERIFIED live). Built by
  hand: `qol` compiles (four unused-dependency warnings) and `qol --help`
  lists `cd`, `hist`, `alias-gen`, `clip`, `sysmon`, but each only prints
  its arguments ("sysmon: monitoring (interval=2.0s)"): no useful tool.
  Found:
  - F36: the first worker wrote the literal `[written: …]` stub, S5's
    placeholder for a past write's content, as the content of new writes
    (`lib.rs`, `main.rs`, `clip.rs` "wrote 1 lines"), saw it on reading
    back, and rewrote them: the model imitates the stub it sees in its own
    earlier calls.
  - F37: the last `src/cd.rs` attempt compiled (148 lines changed) and
    failed only Lint (`-D warnings`, a `println!` literal argument); S6's
    leniency covers only the change that creates the manifest, not a crate
    an earlier task of the same turn created. The retry rewrote the file
    from the base and brought back compile errors its first attempt had
    fixed.
  - F38: the 300 000-token `src/cd.rs` attempt spent most of its turns
    guessing `fuzzy-matcher`'s API (`PerlRegex`, `fuzzy_matcher::regex`,
    `StrFuzzyMatcher`, none exists): its read tools stay inside the
    project, so no call can show it a dependency's source or docs.
  S10 (T-361) done; I-083's exit criterion is not met.
- 2026-12-03 — the user's "go with the recommendations, start S11": F36
  `write_file` refuses content that is only the written stub; F37 a failed
  `Lint` lints the project without the change, and a project that already
  fails `-D warnings` judges the change without it. F38 is deferred: no
  option was recommended, and reading dependency sources outside the
  project widens the security boundary. S11 (T-362) starts.
- 2026-12-03 — S11 built: tests seen failing first (F37 also under
  sabotage), gate passed. The live rerun is UNVERIFIED: LM Studio again
  refuses to load the 35B ("Failed to load model" at 32k and 24k).
- 2026-12-03 — live run S (the user's "use kilo free model for test"; Kilo
  `nvidia/nemotron-3.5-super-vl:free`, keyless login, S11 built): 27 min,
  exit 5 (five failed tasks), and a working tool. Two whole-crate tasks
  (`Cargo.toml`, `src/main.rs`, `README.md`) and two `src/main.rs` tasks
  failed Budget at 200 000 (the cloud limit) after 10–13 worker turns of
  ~16k tokens each; one coordinated child failed Budget at 99 995; a crate
  task, a `src/main.rs` task (Tests failed once, then VERIFIED), and a
  README task merged. Built by hand: `wd` (225 lines, no dependencies)
  builds with no clippy warning, its 3 tests pass, and `wd add`, `wd
  <name>`, `wd list`, and a missing name (exit 2) work, a path with a space
  included; `wd rm` was not run by hand (a safety check reads it as a file
  removal) but its test passes. The README's shell wrapper lists `remove`,
  which the binary does not accept. No write was refused as the stub and no
  Lint was judged on the base's bar: F36 and F37 are UNVERIFIED live.
  Found:
  - F39: the first task's worker reported "Builds cleanly" after the 85%
    budget warning, called once more to run the tests, and the attempt
    ended on Budget with "Nothing was applied": a change that compiles is
    discarded when the budget runs out, without validation.
- 2026-12-03 — S11 (T-362) done; I-083's exit criterion is met on Kilo (run S) but not on LM Studio, which cannot load the 35B now.
- 2026-12-03 — the user's "yes" on F39: a worker whose budget runs out after it wrote a file hands the change to validation. S12 (T-363) starts; test seen failing first, the no-write guard seen failing under sabotage.
- 2026-12-03 — live run T (Kilo free nemotron, keyless, S12 built): the
  turn's first delegation was refused (`constraints` must be an array of
  strings, the model's argument), then every call answered 429
  `PROMOTION_MODEL_LIMIT_REACHED` ("Sign up for free to continue … or come
  back later"); the turn stopped after its retries, exit 1, no files.
  Kilo's keyless free quota is spent for now: S12's rerun is UNVERIFIED.
- 2026-12-04 — LM Studio loads the 35B at 32k again. Live run U (35B,
  S11 and S12 built), 49 min, exit 5: a whole-crate task (`Cargo.toml`,
  `src/`) failed on its 1800 s time limit after 34 turns, reported as
  "Usage: 34 model turns, 34 tool calls, 0 tokens"; a second crate task
  merged VERIFIED. `write_file` refused the written stub three times across
  both workers ("the content is the note that stands in for an earlier
  write's text"), and the second worker went on to merge: F36 seen live. No
  budget ran out and no Lint was judged on the base's bar (F39, F37
  UNVERIFIED live). Built by hand: `qcmd` (544 lines; clap, serde,
  chrono, crossterm, dirs) builds with no warning; `qcmd run "git
  status"` records it, `history` lists with counts and times, `search git`
  finds it, `alias add/list/remove` work, `preset add/list` work over five
  built-in groups, and data lands in `~/.config/qcmd/*.json`. Rough edges:
  `preset run` only lists a group's commands; a missing preset exits 0;
  the interactive `search` with no query needs a terminal (ENXIO here, so
  UNVERIFIED). Noted:
  - F40: a task stopped by its time limit reports "0 tokens" after 34
    model turns; the usage line shows a count it does not have.
  With run S (Kilo nemotron, `wd`), the user's prompt has now yielded a
  tool that builds and runs on both models: I-083's exit criterion.
  S12 (T-363) done.
- 2026-12-04 — live run V (Kilo nemotron with the user's key, a copy of
  its `kilo` entry in the scratch home, deleted after the run; S11 and S12
  built): 22 min, exit 5. Two whole-crate tasks failed on their duration
  limit (201 s of 143, 194 s of 152 left) after four attempts whose budget
  ran out; each attempt's change went to validation and failed TypeCheck
  (F39 seen live four times; "token budget ran out; the change so far goes
  to validation"). `write_file` refused the written stub twice (F36). Two
  later tasks merged VERIFIED. Built by hand: `tqol` (7.2 KB in 65 dense
  lines; clap, chrono) builds with no warning; `notes add/list/view/remove`
  keep `~/.tqol/notes.txt`, `cheat --list` and `cheat tar` print sheets
  (an unknown topic exits 1), `timer 2` counts down and ends after 2 s,
  `sysinfo -d -n` prints host, memory, load, mounts, and interface bytes.
  Usage errors exit 0.
- 2026-12-04 — I-083 closed by the user ("run kilo too, then close") on its
  exit criteria: a tool that builds and runs on LM Studio 35B (run U) and
  on Kilo nemotron (runs S and V). Left as found: F38, F40, the 20B's lack
  of tool calls.
