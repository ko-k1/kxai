# I-082 Alpha hardening: what a user runs works, proven by linked tests

Status: approved (2026-11-29)

## Why

The user, 2026-11-29: implementation has outrun testing; trying the TUI shows
bugs and inconsistent logic "everywhere". Before the pre-release
([milestones](../../docs/operations/release.md#release-milestones)) koteli is
exercised as a user runs it, the defects found are fixed at their root, and
each fix is held by two kinds of test: a **unit** test of the function, and a
**linked** test that runs the real binaries together so the functions are
proven to be wired to each other. Refactoring happens alongside, only where a
fix lands in logic duplicated or split across callers, to avoid fixing the
same defect twice.

## Test layers this Initiative adds

| Layer | Runs | Lives in | Required for |
|---|---|---|---|
| Unit | one function or component, in process | `#[cfg(test)]` beside the code | every behavior change (already the rule) |
| Linked (end-to-end) | real `kotelid` + `koteli-cli` processes, isolated `HOME`, a scripted OpenAI-compatible fixture server on port 0 | a new `apps/cli/tests/end_to_end.rs` beside `binary_smoke.rs` | every defect this Initiative fixes on a user path, and the core scenarios below |
| Live (manual, `#[ignore]`) | the same scenarios on LM Studio `qwen3.6-35b-a3b-uncensored-hauhaucs-aggressive`, context 65,536 | the same file, `#[ignore = "calls the local LM Studio model"]` | S5 evidence; never the gate |

Today only 9 integration test files exist (about 2,900 lines);
`koteli-application`, `koteli-agents`, and `kotelid` have none, and the
live delegation check is a manual skill, not a test.

## Findings from the first exploratory run (2026-11-29)

Run against the real binaries (`kotelid`, `koteli-cli`, `koteli`) built from
`94c83c79`, with an isolated `HOME`, the `mock` provider, then the
live-check stub; the TUI driven through a pty and rendered with `pyte`.

| # | Where | Seen | Severity |
|---|---|---|---|
| F1 | first run | A fresh `~/.koteli/agents.toml` is seeded with `[default] provider = "anthropic"` (and planner `openai`, architect `lm-studio`, reviewer `opencode-zen`), while the daemon runs `mock`. `koteli-cli status` says `LLM Provider mock, configured`, yet the first chat turn fails: `profile "build" backend creation failed: API key required for 'anthropic'`. Startup logs 4 missing-key warnings. Breaks "runs offline with no required env vars". Source: `crates/infrastructure/src/agent_profiles.rs` template. | blocking |
| F2 | `config show` / `config validate` | Outside a project with `.koteli/koteli.toml` (the normal case before `/init`) both ignore `~/.koteli/koteli.toml`: `show` prints "No koteli.toml found", `validate` passes a home file with an unknown key (`llm_provder`) as "nothing to validate", exit 0. Source: `apps/cli/src/commands/config/mod.rs` needs a project root first. | high |
| F3 | project discovery | A project outside `$HOME` walks up past it and takes the first ancestor `.koteli/koteli.toml` as its project config (seen: a scratch home took the real `~/.koteli` as "project"). | low (edge) |
| F4 | TUI help | The key column is too narrow: `Ctrl+A / Ctrl+ELine start`, `Ctrl+D / DeleteDelete`, `Ctrl+Y / Ctrl+TPaste`. | medium |
| F5 | TUI task list / detail | Kind column cut to `implemen`; the Attempt line is cut at `read at world v` instead of wrapping; the Events pane is empty for a task that ran. | medium |
| F6 | TUI status bar | `ctx ▬▬▬ 0/?`: the context window is unknown on a profile that declares none. | low |
| F7 | verdicts, all clients | `Check Claims: passed (1. unchecked: …)` on a VERIFIED task: "passed" for a claim nothing checked. | decision |
| F8 | wording, all clients | A `Merged` task's attempt says `committed`, while git shows the change uncommitted (`M src/util.rs`). | decision |
| F9 | `koteli-cli task cost` | Rejects a task id (`unexpected argument`), though described as cost per task. | low |
| F10 | `koteli-cli ask` stream | Showed one lifecycle line (`created -> ready`) and nothing until `done`. | medium |
| F11 | `config` help | `show` and `validate` have no description in `config --help`. | low |
| F12 | test tooling | The live-check stub crashes on any prompt without `TARGETS:` (`AttributeError`), so a plain chat question retries 6 times and fails; manual TUI runs on the stub cannot ask questions. | tooling |

### Live run on LM Studio (2026-11-29)

`qwen3.6-35b-a3b-uncensored-hauhaucs-aggressive` at
`http://192.168.0.200:1234/v1`, context 65,536, same scratch setup. Worked:
a question (two `read_file` calls, correct answer, 28 s, CLI and TUI); a
delegation asked for by name (`run_coding_task`) merged VERIFIED in 1 m 44 s
with all checks passing and a memory item; the model's own chat-turn edit was
correct (5 tests pass).

| # | Where | Seen | Severity |
|---|---|---|---|
| F13 | routing, chat | "Add a public function sub … with a unit test" was routed `new_task with targets src/util.rs`, but the model edited the file itself (`edit_file`, `bash`): no task, no validation pipeline, no claims, no memory. Delegation ran only when the message named `run_coding_task`. With a real model the worker pipeline is skipped by default. | high |
| F14 | evidence | That chat turn ran `cargo test --lib util::tests`, not the exact validation command, so no check evidence was kept. Answers I-081's UNVERIFIED: a real model does not run the exact command. | decision |
| F15 | TUI delegation | Handing work to a validated worker asks "Destructive command required / Allow destructive tool?"; the "Delegating … 2m 12s" timer counts while the dialog waits; the composer shows `Thinking…` while waiting on the human. | medium |
| F16 | `koteli-cli ask` stream | A tool marker is glued to the text: `Let me show you what was added:⚙ read_file`. | low |
| F17 | task status | The attempt says `read at world v1`, though the outside edit observed at its start made v2. | medium |
| F18 | world attribution | After a fresh world, `helper` is shown `v1 by chat …` though that chat turn only added `sub`: the first version claims every definition it first saw. | medium |

### Live run on LM Studio after S5a (2026-12-01)

Built from `40d7dd48`, same model and scratch setup (git-initialised fixture
project), the user's path: `koteli-cli login lm-studio --base-url …`, a
daemon started with no model flags, `ask --model lm-studio/qwen3.6-…`.
Worked: a question (two `read_file`, correct, 38 s); after a daemon restart a
plain change request with no tool named was delegated by `decide` and merged
VERIFIED in 72 s, all six checks passing (F13 fixed live); an outside edit
kept through the next merge; `task cancel` stops a running task at once with
nothing applied; `task retry` of it merged VERIFIED in 143 s. Reproduced live:
F17 (the attempt after an outside edit says `read at world v1`; the edit made
v2, the merge v3) and F18 (`helper … v1 by task-…` for a task that only added
`sub`). Not yet run: steer, resume, the TUI.

| # | Where | Seen | Severity |
|---|---|---|---|
| F21 | delegation, model choice | A model picked by `ask --model` or `/model` on a running daemon runs the chat turn, but the delegated worker runs the daemon's startup model: the first change request ran on `mock` (`[mock response to: …]`, 0.6 s) and failed `files_written` twice. Root: `DelegatingTurn` and `TaskRequest` carry only the profile, `Task` has no model, and a profile-less worker resolves the startup backend (`agent/factory.rs` `resolve_attempt_backend`, `backend_registry.rs` default). The S10 note "reaches delegated workers only after a restart", seen as a silent wrong-model run. A fix adds a persisted task field. | high |
| F19 | `ask` delegation approval | Without `--yes` the routed delegation is refused as `destructive tool blocked by user`; S3 stopped calling a delegation destructive in the TUI only. | low |
| F20 | `ask` after a routed task | After a refused, cancelled, or failed routed task the turn ends with "send it again with what must hold when it is done (acceptance criteria)", advice unrelated to why it stopped; a refused one exits 0. | medium |
| F22 | `ask` failure report | A failed routed task's whole report (targets, plan, checks, agent report) is printed twice. | low |
| F23 | `task` help | `list`, `status`, `cancel`, `retry` have no description in `task --help` (F11's fix covered `config` only). | low |
| F24 | `koteli-cli models` | Lists LM Studio's `text-embedding-nomic-embed-text-v1.5` as a chat model one can pick. | low |
| F25 | steering | `agent steer <id> ask "…"` reached the worker, which acted on it, but its change then failed Lint and the retry started without the ask: the merged file lacked what the human asked. | medium |
| F26 | TUI task list | The ID column shows the first 8 digits of the UUIDv7 id, its creation time, so a task and its retry read alike (`01a23026` twice). | low |

Seen and not a defect: an interrupted task that left no checkpoint stays
`Failed (interrupted)` at restart and `task retry` finishes it; the worker
dropping a trailing outside-edit comment while rewriting the file it read
is model output (a non-goal); `/tasks` lists oldest first with the cursor
on the first row.

F6 refined: `ctx 0/?` shows only when no profile declares a context window;
with `context-window = 65536` the TUI showed `3309/65.5K`.

Not a defect: `ask --output json` prints its error on stderr in text; the
[CLI exit contract](../rules/architecture.md) keeps errors on stderr.

## Slices

- **S1 — the linked test layer.** `apps/cli/tests/end_to_end.rs`: a Rust
  fixture model server (scripted OpenAI-compatible, port 0, answers chat and
  `TARGETS:` delegations), real `kotelid` and `koteli-cli` with an isolated
  `HOME`, each scenario owning its processes. Scenarios: a question is
  answered; a one-file delegation merges and `task status`, `world entity`,
  `memory list` agree on it; a change that breaks a test is rejected with the
  failing check named. The testing-strategy page names the unit and linked
  layers and when each is required; the gate runs the layer. Fix F12 in the
  stub. Acceptance: `cargo test -p koteli-cli --test end_to_end` passes 3
  scenarios, each seen failing once under a sabotaged daemon.
- **S2 — first run works offline (F1, F2, F11).** The seeded `agents.toml`
  follows the daemon's provider (offline `mock` by default) with the other
  providers as commented examples; `config show`/`validate` read the home
  file without a project. Linked test: a fresh `HOME`, no flags, a question is
  answered by `mock`; a home typo fails `config validate` with exit 2.
- **S3 — TUI readability (F4, F5, F6, F15).** Help, task list, and task
  detail render without overflow or truncation at 140 and 80 columns; task
  detail loads the task's events; the delegation approval is not called
  destructive, and its wait is shown as a wait. Unit render tests per view,
  and the pty check.
- **S4 — what a status says (F7, F8, F9, F10, F16).** The user decides the
  words: an unchecked claim's state, "committed" vs. applied to the working
  tree, `task cost <id>`; the `ask` stream shows each lifecycle step and
  keeps tool markers on their own line. One renderer per fact where the CLI,
  TUI, and GUI disagree (refactor-safely, own commit).
- **S5 — the real-model path (F13, F14, F17, F18).** The user decides how a
  coding request reaches the worker pipeline with a real model (the router's
  default mode, or the chat prompt and tools); an attempt names the world
  version it actually read; a fresh world attributes a definition only to a
  version that changed it. Linked tests with the fixture model, then a live
  run on LM Studio (`#[ignore]`, `base_url http://192.168.0.200:1234/v1`,
  context 65,536): question, a coding request, steer, cancel, retry, resume
  in the CLI and the TUI; each new defect is added here as F19+ and queued or
  deferred with the user.

Refactoring stays inside the slice whose fix needs it.

## Non-goals

New systems or gap rows; opportunistic cleanup of Partial rows a found
defect does not touch; assertions on model output quality; the GUI beyond
what F7–F10 share with it (UNVERIFIED on Linux unless run).

## Exit criteria

The linked layer runs in the gate with the core scenarios; S2–S4 fixed and
held by unit and linked tests; S5 run on LM Studio with every finding fixed
or deferred by the user; no blocking finding open.

## Progress

- 2026-11-29 S1 done (T-336): `apps/cli/tests/end_to_end/` runs three
  scenarios on the real binaries; `kotelid` refuses `--port 0`, so the
  harness picks two free ports and retries once on a bind race.
- 2026-11-29 S2 done (T-337): the seeded `agents.toml` names no provider,
  and a provider-less profile runs on the daemon's model; F1's root was
  that every client sends `default_agent` (`build`), so an empty roster
  fails too (`agent profile "build" is not configured`). F3 untouched.
- 2026-11-30 S6–S10 added by the user's request: connect a provider and
  pick any model ([plan](2026-11-30-connect-and-models.md)); keys in a 0600
  file, `llm_*` removed from `koteli.toml`.
- 2026-12-01 S4 done (T-348). The user chose: a claims check reads
  `recorded (<counts>)`; a merge reads `applied to the working tree`;
  `task cost` takes an optional id. Wire values kept (`passed`,
  `committed`). F10's root: routine progress folded every line inside
  1 s and never flushed the last fold; steps now go out at once.
- 2026-12-01 S5a done (T-349). The user chose `decide` as the default for
  every turn (F13): every client sends `default_agent`, so auto mode's
  `decide` never applied to the F13 run. F14: exact command only, and a
  narrower run is told so. Left for S5: F17, F18, the live LM Studio run.
- 2026-12-01 S5 live run, CLI half: F13 holds live; F17 and F18 reproduced;
  new F19–F24, F21 high (a picked model never reaches delegated workers
  until a restart). Steer, resume, and the TUI not yet run. For the user:
  approve a persisted model field on tasks for F21, and order the fixes.
- 2026-12-01 S5 done. The user approved F21's task field ("ok") and asked
  for everything working cleanly, in any order. Fixed, each with a unit test
  and, on a user path, a linked test, all seen failing first: F21 (a task
  keeps its turn's `provider/model`, an optional record field), F17 (the
  attempt's version is read again after the factory observed outside
  edits), F18 (a file's pre-commit definitions enter at v0), F19/F20/F22
  (a stopped delegation's wording, a refusal exits 5), F23, F24, F25 (a
  steer goes into the rejected attempt's retry feedback), F26. Rechecked
  live on LM Studio from fresh binaries: the change on `--model` with the
  daemon on `mock` and no restart merged VERIFIED on qwen in 59 s; F17
  `read at world v2`; F18 `helper v0`; refusal exit 5; steer, cancel,
  retry, resume from a checkpoint and from none; the TUI's approval, deny,
  merge, `/models`, and task detail.
- 2026-12-01 live layer added (T-351): `live_model.rs`, three ignored
  scenarios on LM Studio (question, change on the picked model, cancel),
  3 passed in 130 s; the change one failed with F21 undone. I-082 closed by
  the user.
