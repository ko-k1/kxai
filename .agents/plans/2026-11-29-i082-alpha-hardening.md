# I-082 Alpha hardening: what a user runs works, proven by linked tests

Status: proposed (2026-11-29)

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
- **S3 — TUI readability (F4, F5, F6).** Help, task list, and task detail
  render without overflow or truncation at 140 and 80 columns; task detail
  loads the task's events. Unit render tests per view, and the pty check.
- **S4 — what a status says (F7, F8, F9, F10).** The user decides the words:
  an unchecked claim's state, "committed" vs. applied to the working tree,
  `task cost <id>`; the `ask` stream shows each lifecycle step. One renderer
  per fact where the CLI, TUI, and GUI disagree (refactor-safely, own commit).
- **S5 — live run on the local model.** A `lmstudio-local` profile
  (`base_url http://192.168.0.200:1234/v1`, context 65,536); the S1 scenarios
  plus a TUI session (question, delegation, steer, cancel, retry, resume)
  run on it; each defect found is added here as F13+ and queued as a slice
  or deferred with the user. Blocked: the host answered ping on 2026-11-29
  but TCP 1234 was closed (LM Studio not serving on the LAN interface).

Later slices come from S5's findings; refactoring stays inside the slice
whose fix needs it.

## Non-goals

New systems or gap rows; opportunistic cleanup of Partial rows a found
defect does not touch; assertions on model output quality; the GUI beyond
what F7–F10 share with it (UNVERIFIED on Linux unless run).

## Exit criteria

The linked layer runs in the gate with the core scenarios; S2–S4 fixed and
held by unit and linked tests; S5 run on LM Studio with every finding fixed
or deferred by the user; no blocking finding open.
