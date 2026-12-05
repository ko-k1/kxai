# CLI refactor: one copy of each process, dead code out, unreachable commands removed

Status: complete — 2026-12-05

## Goal

`koteli-cli` keeps one implementation of each duplicated process, drops the
code nothing reaches, and stops offering commands that do nothing a user can
use, with every change behavior-preserving except the removals and the one
inconsistency fix below, each shown by a test seen failing first.

## Evidence gathered before planning

Baseline on `origin/dev` db251f33: `cargo test -p koteli-cli` 214 passed,
3 ignored (177 unit, 13 binary smoke, 24 end-to-end). No crate depends on
`koteli-cli` and its integration tests import nothing from its library, so
its `pub` items are reached only by `main.rs` and its own tests.

Each item below was read in code, not taken from a survey:

- `gateway/local.rs:41-85`: `impl TaskGateway for LocalGateway` is
  unreachable; the only `LocalGateway` (`chat/mod.rs:109`) goes to
  `run_chat_session`, bound `ChatGateway + StatusGateway + ChatAgentGateway`.
- Three attach methods for one call: `ChatAgentGateway::attach_session`,
  `::attach_session_with_events`, and `ConversationGateway::attach_with_events`;
  `daemon.rs:126-140` and `:249-264` are the same body, and `:142-151`
  only forwards. In `koteli-client`, `chat_session_attach_sequenced` *is*
  `chat_session_attach_with_events(.., &[], ..)` (`client.rs:1018`).
- `.map_err(map_request_error)` 40 times in `gateway/daemon.rs`.
- The pruned-history restart (`EventGap` + `HistoryUnavailable` + no cursor
  yet) written twice: `daemon.rs:400-415` and `:568-583`.
- `ClientTokenGateway`: one implementor, no test fake, callers use the
  concrete `DaemonGateway`: indirection only.
- `ask.rs:505-547` (`Prompt`) and `:548-581` (`ConfirmRequest`), when
  interactive, are the same block but for the kind and label;
  `render_turn` is 220 lines.
- The retry line `retrying {}/{} in {} · {}` built in `ask.rs:492-499` and
  `chat/render.rs:145-149`.
- `serde_json::to_writer(..)` + `writeln!` repeated at 17 command sites, plus
  local wrappers `world.rs:71` and `login.rs:185`.
- `chat/session.rs:316-324` `render_deltas` only calls `render_deltas_as(.., true)`.
- `peer.rs:73` `handle_peer`: 137 lines, one arm per subcommand.
- `koteli-cli start` builds a runtime with no listener and logs a heartbeat
  until Ctrl+C; `dev/gaps.md:325`: "no client reaches it, and since only
  agents create tasks nothing gives it work".
- `koteli-cli metrics` is `status` without the provider rows
  (`status.rs:16-21`); with `--output json` both print the same document.
- `koteli-cli log` is `trace` with a time on each line and other header and
  footer words (`trace.rs:63-127`); JSON output is identical.
- Inconsistency: new chat's `/undo` adds "The coding task it delegated keeps
  its merged change." when `delegated_kept`; the resumed chat's
  (`resume.rs:260-286`) builds the same line without it.

Checked and not planned: the two `map_config_error`s map different variants
(`Environment`, `Credentials`), so merging them changes exit codes; the thin
per-command gateway traits other than `ClientTokenGateway` each have a test
fake and are the CLI's test seam (rules/rust.md, CLI tests).

## Scope

- In: `apps/cli/src/**`, `apps/cli/tests/binary_smoke.rs`, `CHANGELOG.md`,
  the docs pages naming `start`, `metrics`, or `log`
  (`docs/architecture/architecture.md`, `docs/architecture/configuration.md`,
  `docs/agents/interaction-model.md`, `dev/gaps.md`), a new
  `docs/migrations/` guide if B is agreed, this plan.
- Out: compatibility bridges still inside their migration release (the
  hidden `conversation` command, `ask --profile`, the `conversation <id>`
  stderr line, `task create` guidance — the release after 0.1.0 has not
  shipped); `koteli-client`, the daemon, protocol, TUI, GUI; new
  dependencies; one REPL for new and resumed chat (see Follow-ups).

## Changes

### A. One copy of each process, dead code out (no behavior change)

| # | Change | Files |
|---|---|---|
| A1 | Delete `LocalGateway`'s unreachable `TaskGateway` impl. | `gateway/local.rs` |
| A2 | One `ChatAgentGateway::attach(run, cursor, events, deltas)` replaces the three attach methods; the daemon gateway has one body, the local one ignores `events` as today. | `gateway/{mod,daemon,local}.rs`, the fakes in `ask.rs`, `chat/session.rs`, `chat/resume.rs` |
| A3 | `impl From<ClientError> for CliError` (the body of `map_request_error`), so the 40 maps become `?`; connection errors keep their explicit mapping. | `gateway/daemon.rs` |
| A4 | One `pruned_start` rule for both history restarts. | `gateway/daemon.rs` |
| A5 | `ClientTokenGateway` becomes inherent methods on `DaemonGateway`. | `gateway/{mod,daemon}.rs`, `commands/clients.rs` |
| A6 | `ask`: one `answer_prompt` for `Prompt` and interactive `ConfirmRequest`; `render_turn` split into one helper per event; the retry line built once in `output/format.rs` for `ask` and chat. | `commands/ask.rs`, `commands/chat/render.rs`, `output/format.rs` |
| A7 | `output::format::write_json_line` replaces the 17 copies and the two local wrappers. | `output/format.rs`, 12 command files |
| A8 | Drop the `render_deltas` wrapper; `handle_peer` dispatches to one function per subcommand. | `commands/chat/session.rs`, `commands/peer.rs` |
| A9 | `commands`, `gateway`, and `output` become crate-private (`main.rs` uses only `Cli`, `run`, `initialize_process`, `default_log_level`, `CliError`), so rustc's dead-code lint reports what nothing calls; delete what it reports. | `lib.rs`, whatever it reports |

### B. Remove commands that do nothing a user can use (behavior change; CHANGELOG `Removed`)

Following the `task create` precedent: hidden from help for one migration
release, then deleted.

| # | Change | Files |
|---|---|---|
| B1 | `start`: any old invocation, whatever its flags, says to run `kotelid` and exits 2; its seven flags, heartbeat loop, and `initialize_runtime` go. | `commands/start.rs`, `commands/init.rs`, `lib.rs`, `help_snapshot.txt` |
| B2 | `metrics`: a hidden alias that runs `status` (text gains the provider rows; JSON unchanged). | `commands/status.rs`, `lib.rs`, `help_snapshot.txt` |
| B3 | `log` merged into `trace`: `trace` prints each event's time; `log` a hidden alias of it. | `commands/trace.rs`, `lib.rs`, `help_snapshot.txt` |

### C. One inconsistency fixed (CHANGELOG `Fixed`)

| # | Change | Files |
|---|---|---|
| C1 | One `undo_line(&result)` for both chats, so a resumed chat's `/undo` also says a delegated task keeps its merged change; one `/help` table with the two lines that differ. | `commands/chat/{session,resume,render}.rs` |

## Behavior and compatibility

A and C1's `/help` table: none. C1: a resumed `/undo` gains one sentence
when `delegated_kept`. B: CLI only, no wire, persisted, or config change;
`start`, `metrics`, `log` keep parsing for one release (compatibility.md, CLI
row) with a new `docs/migrations/2026-12-cli-commands.md`. A9 narrows the
library's Rust paths, which no crate uses.

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A1-A9 no behavior change | unit, binary smoke, end-to-end | the 214 tests unchanged before and after each slice; the daemon gateway's fake-daemon attach and history tests |
| A3 error categories kept | unit | a table of `ClientError`s to exit status, against `map_request_error` before the change |
| B1 `start` refused with guidance | binary smoke | exits 2 naming `kotelid` (before: runs until killed, so the test fails on its timeout) |
| B2 `metrics` runs `status` | binary + unit | hidden from help (snapshot); text shows the provider rows |
| B3 `trace` shows times, `log` is its alias | unit | a fixed event stream: each `trace` line carries its time; `log` output equals `trace`'s |
| C1 resumed undo names a kept task | unit | fake gateway returning `delegated_kept`: the sentence present (absent before) |

## Verification

Per slice: `cargo check -p koteli-cli --all-targets`, `cargo test -p
koteli-cli`. At the end: `python .agents/skills/verify-change/scripts/gate.py`.
Live, the real binaries with a scratch `HOME` on the `mock` provider:
`start`, `metrics`, `log`, `trace`, `status` against a scratch `kotelid`;
new and resumed chat `/help` and `/undo` driven with `drive-cli-chat`.
The disk has 4 GB free, so the worktree builds into the main checkout's
`target/`.

## Risks and rollback

A2 and A3 touch every daemon call: the fake-daemon tests and the exit-status
table guard them. Each slice is its own commit, so any one reverts alone.

## Approvals needed

- B1-B3: removing three CLI commands (hidden for one release, migration guide).
- A9: narrowing `koteli-cli`'s library `pub` paths (no consumer).

## Follow-ups (not in this plan)

- One REPL for new and resumed chat: they keep two loops, two input models
  (the composer vs forwarded stdin lines), and two undo models (client-held
  history vs the daemon's). Merging moves a new chat onto the session API,
  so its conversation would be stored like a resumed one: a design change
  for its own plan.
- `chat --api-key` puts a key in shell history now that `login` stores one.

## Progress log

- 2026-12-05 — Surveyed `apps/cli` (three read-only explorers, each claim
  re-read in code), baseline 214 passed / 3 ignored; plan drafted.
- 2026-12-05 — Agreed by the user: A, B (all of `start`, `metrics`, `log`),
  and C, A9 included; one PR with a commit per slice.
- 2026-12-05 — Built A1, A9 (rustc then found `print_table` and the
  `DaemonChatGateway` re-export unused), A2, A3, A5, A6, A7, A8, each its own
  commit, `cargo test -p koteli-cli` 214 passed / 3 ignored after each.
  Dropped on review: A4 (the shared `pruned_start` cost 9 more lines than the
  duplicated 3-line guard) and the `handle_peer` split (a flat dispatcher of
  five short arms; a split adds signatures and removes no duplication).
- 2026-12-05 — B1 built: `start` refuses with guidance (smoke test seen
  failing first: the old command still ran at its 10 s deadline), docs,
  migration guide `docs/migrations/2026-12-cli-commands.md` (start row),
  CHANGELOG `Removed`. 215 passed / 3 ignored.
  Next: B2 (`metrics` → hidden alias of `status`, add its guide row), B3
  (`trace` shows times, `log` hidden alias; guide row; docs in
  `event-system.md`, `observability.md`, `node-graph.md`,
  `interaction-model.md`), C1 (one `undo_line`, one `/help` table), then
  the gate, live checks, journal line, and the PR. The session stopped here
  at the usage limit.
- 2026-12-05 — The A slices and B1 merged in #627, and the rest went on a
  new branch. B2: `metrics` runs `status` after a notice on stderr, hidden
  from help. B3: `trace` prints each event's time; `log` runs `trace` after
  a notice, hidden. C1: one `undo_line` and `help_text` for both chats.
  Each was seen failing first: the hidden-alias unit test, the help
  snapshot, the `metrics` and `log` smoke tests (a notice line missing), the
  `trace` time assertion, and the resumed-undo test (the kept-delegation
  sentence missing). The smoke tests fail before connecting (an unknown
  `--daemon` remote, a malformed id), since discovery falls back to
  127.0.0.1:42137 whatever HOME says (proposal P58).
  `cargo test -p koteli-cli`: 180 + 16 + 24 passed, 3 ignored.
  Live: on the real binary, `metrics` and `log` print their notice, then
  run `status` and `trace`; none of the three removed commands is in
  `--help`. In a pty (drive-cli-chat), a new chat's `/help` text is
  unchanged, `/undo` after a mock turn says "Took back the last turn; it
  changed no files.", exit 0, termios restored. UNVERIFIED live: `trace`'s
  times against a real daemon's task, and a resumed chat's `/help` and
  `/undo` (both need a running daemon; unit tests cover them). Found, not
  fixed: `koteli-infrastructure`'s `usage_log` test reads its log without
  flushing a `tokio::fs::File` write, so it fails under load.
