# Scripted ask: one chat turn through the daemon

Status: complete — 2026-10-26 (merged in #41)

## Goal

Scripts can ask for work again (ADR-0012 removed `task create`, and
`dev/gaps.md` lists "Asking for work without a terminal" as not started).
`koteli-cli ask "<prompt>"` runs one chat turn in the running daemon, in a
new chat session, so its agent can delegate tasks that every client sees under
that session. It prints the reply and exits when the turn ends; a turn that
delegates ends after the delegated work does.

## Today (checked in code)

- `koteli-cli chat` is an interactive REPL over a `LocalGateway`: its own
  in-process runtime, so anything it delegates never reaches the daemon and
  dies with the process. It sends no profile, so the turn gets no `bash`
  grant and is never offered `run_coding_task`
  (`turn_permissions(None)` in `crates/application/src/daemon/chat.rs`).
- `DaemonClient` already has `chat_agent_start`, `chat_agent_confirm`,
  `chat_session_attach`, and `chat_session_cancel`; only `LocalGateway`
  implements the CLI's `ChatAgentGateway`.
- An unknown profile is an error, never a fallback.

## Behavior

`koteli-cli ask [OPTIONS] <PROMPT>`; `-` reads the prompt from stdin.

- Connects to the daemon like `task list` (discovery from the current
  directory); no daemon is the unavailable exit status (3).
- Starts a turn with a new conversation id (a UUID v7, which every task it
  delegates records as its session), `root` = the current directory (or
  `--root`), and `--profile` (default `build`, the TUI's Build agent; the
  profile must grant write and bash for the turn to delegate).
- Streams the turn: assistant text to stdout, tool calls and progress to
  stderr, so `ask ... > reply.txt` keeps only the answer.
- Confirmations: `--yes` sets `allow_destructive`, so destructive tools and
  delegation run without asking. Without it each confirmation is denied and
  stderr says which tool and to rerun with `--yes`; the turn goes on with
  the denial, as in the TUI.
- `--timeout <secs>` cancels the daemon turn and exits unavailable (3) when
  it passes; Ctrl+C cancels the daemon turn too (`chat_session.cancel`).
- Exit status: 0 when the turn completes; a failed turn is internal (1)
  with the daemon's message; invalid input (2) for an empty prompt or bad
  root.
- `--output json` prints one object at the end: `session`, `reply`,
  `status`, and `denied` (tools refused); nothing streams to stdout.
- The session id is printed to stderr at the start (text mode) so the
  session's graph can be found in the dashboard and TUI.

Not in scope: continuing a session across runs (history lives in each
client), interactive confirmation prompts.

## Files

- `apps/cli/src/commands/ask.rs` (new): the command and its use case over
  `ChatAgentGateway`; `commands/mod.rs`, `lib.rs` (subcommand),
  `help_snapshot.txt`.
- `apps/cli/src/gateway/daemon.rs`, `gateway/mod.rs`: `DaemonGateway`
  implements `ChatAgentGateway` (start, attach, confirm) plus a cancel.
- `apps/cli/src/commands/chat/render.rs`: reused for event text if it fits;
  otherwise `ask` renders its own lines.
- `crates/protocol/src/method.rs`: `TASKS_COME_FROM_AGENTS` names
  `koteli-cli ask` for scripts.
- Docs: `docs/agents/interaction-model.md` (CLI), the migration guide's
  "What to do instead", `dev/gaps.md`, `README.md`,
  `.agents/reference/commands.md`, `CHANGELOG.md`.

## Tests

- Use case over a fake `ChatAgentGateway`: streamed text goes to stdout and
  tool lines to stderr; confirmations are denied without `--yes` and listed
  in JSON; `--yes` sets `allow_destructive`; a failed turn maps to exit 1;
  the timeout cancels the turn.
- `DaemonGateway` chat calls against a fake TCP daemon (frame-level, like
  the GUI gateway test).
- Binary smoke: `ask` with no daemon exits 3; an empty prompt exits 2.
- Live: a scratch daemon on the fake model (scratch `HOME`); `ask --yes`
  delegates, the task appears in `task list` under the printed session, and
  the command exits 0 after the task ends; without `--yes` the delegation
  is denied.

## Compatibility

Additive: a new CLI command. The guidance text changes wording only.

## Progress log

- 2026-10-26 — drafted on `feat/scripted-chat`. Next: agreement.
- 2026-10-26 — agreed as drafted. Built. Changes from the draft:
  - A failed turn exits 5 (operation failed), not 1: the CLI has that
    category, and 1 means an internal bug.
  - The conversation id is a UUID v7 minted through koteli-shared's ids,
    since the CLI does not depend on `uuid` and adding it needs approval.
  - Text after a tool step starts a new line; tokens of separate provider
    calls otherwise fuse.
  - The applied migration guide is left as it is (the docs rule); the
    guidance text, the interaction model, and `dev/gaps.md` name `ask`.
  Found live: cancelling the turn leaves its delegated tasks running, as
  after a TUI interrupt; recorded in `dev/gaps.md`, not changed here.
  Verified: CLI 59 unit and 12 binary tests; live against a scratch daemon
  on the fake model — without `--yes` the delegation was denied and named;
  with `--yes` the turn delegated and `task list` showed the task and its
  two children under the printed session; JSON output; `--timeout 1`
  cancelled and exited 3.
