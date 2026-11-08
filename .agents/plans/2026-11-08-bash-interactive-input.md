# Bash Tool: Interactive Input

Status: complete — 2026-11-08

## Goal

A running `bash` call can ask the user for a line of input — a sudo/passwd
password, a y/n answer, a `read -p` value — and the TUI sends that line to the
command's terminal. The daemon never adds the typed line to the model
conversation, the session replay, or logs; the command's own terminal echo and
output remain its result. The TUI masks its buffer when the prompt looks
secret.

## Scope

- In: host-mode (`transactional_host`) `bash`, an optional
  `interactive: true` tool argument, a host PTY runner, a daemon-held input
  registry, the additive `chat_agent.input` RPC, the TUI line-input mode with
  `Ctrl+X`, secret-prompt masking, the `chat_agent.start.interactive_input`
  capability, docs, and focused tests.
- Out: interactive input in OCI mode (returns a clear tool error for now),
  GUI and CLI/`ask` input, per-keystroke/raw terminal mode, full-screen and
  curses programs, redacting secrets a program chooses to echo, operator
  `[[command_tool]]` programs, persisted-format changes, and a Windows
  acceptance run on this Linux host (the scenario is added; run it on Windows
  separately).

## Changes

| File | Change and why |
|---|---|
| `crates/infrastructure/Cargo.toml` | Add `portable-pty = "0.9"` (already used by the TUI and in `Cargo.lock`) so the daemon can run a host command under a real terminal. |
| `crates/infrastructure/src/process/pty.rs` | New blocking PTY runner: open a 120×40 PTY, spawn the shell with `TERM=xterm-256color`, stream output to the existing sink, consume bounded line input, enforce the timeout, kill on cancel/drop, cap output, and sanitize ANSI/`\r` before returning the captured stdout. |
| `crates/infrastructure/src/process.rs` | Extract the platform shell program/args helper shared by the pipe and PTY paths; add `run_shell_interactive_streaming`, which validates `ShellPolicy`, resolves the workdir, and calls the PTY runner. The existing `run_shell*` paths are unchanged. |
| `crates/infrastructure/src/tools/interactive.rs` | New `InteractiveInputs`: a `(conversation_id, call_id)`-keyed bounded sender registry with `register`, `send`, `remove`, and `remove_conversation`. `send` is non-blocking and returns `false` when the call is gone or its queue is full. |
| `crates/infrastructure/src/tools/mod.rs` | Declare/export the input registry and its handle. |
| `crates/infrastructure/src/tools/workspace_bash.rs` | Add the optional `interactive` schema argument. On `invoke_streaming`, register the call's input receiver, pass it through `WorkspaceExecutor` in host mode, remove it afterwards, and reject interactive in OCI mode or when the turn did not declare the capability. Add tests. |
| `crates/application/src/chat_tools/mod.rs` | Let `turn_workspace` take an optional `InteractiveTurn { inputs, conversation_id }` and hand it to `WorkspaceBash`; `per_agent_runtime_with_shell` passes `None`. |
| `crates/application/src/daemon/chat.rs` | Hold one `InteractiveInputs` in `ChatService`; pass the turn's capability into `turn_workspace`; add `input_agent_tool`; remove a conversation's senders when its turn ends; add routing tests. |
| `crates/protocol/src/agent_loop.rs` | Add `ChatAgentInputParams { conversation_id, call_id, input }` and `ChatAgentInputResult { delivered }`; add `#[serde(default)] interactive_input: bool` to `ChatAgentStartParams`; extend round-trip/old-frame tests. |
| `crates/protocol/src/method.rs` | Add `RpcMethod::ChatAgentInput` / `"chat_agent.input"` and its parsing/list tests. |
| `crates/client/src/client.rs` | Add `DaemonClient::chat_agent_input`, like `chat_agent_confirm`. |
| `apps/kotelid/src/handler/chat.rs`, `apps/kotelid/src/handler/dispatch.rs` | Parse the new params, call `ChatService::input_agent_tool`, and return the serialized result. |
| `apps/cli/src/commands/ask.rs`, `apps/cli/src/commands/chat/session.rs`, `apps/gui/src/model.rs`, `apps/gui/src/gateway.rs` | Set `interactive_input: false` in existing start params: those surfaces cannot answer a prompt, so the tool fails fast instead of hanging. |
| `crates/application/src/daemon/chat.rs` tests, `crates/protocol/src/agent_loop.rs` tests | Update the start-params literals and cover the default. |
| `apps/tui/src/daemon/chat.rs` | Set `interactive_input: true` on TUI turns; add `DaemonHandle::send_agent_input(conversation_id, call_id, input)` that queues the input RPC. |
| `apps/tui/src/daemon/service.rs` | Add `DaemonCommand::ChatInput`; execute it against the daemon client and report a delivery failure through the existing `CommandFailed` event. |
| `apps/tui/src/model/chat/mod.rs`, `apps/tui/src/model/chat/entry.rs` | Add the ephemeral `interactive_input` state (call id, buffer, masked flag) and an `interactive` flag on `Running`; initialize/clear it with the turn. |
| `apps/tui/src/model/chat/events.rs` | Read `interactive` from `ToolCallMade` args; refresh the mask from `ToolOutput`; clear the input when its call finishes, the turn ends, or the turn is interrupted. |
| `apps/tui/src/update/chat.rs`, `apps/tui/src/update/chat/bash_input.rs` | Route keys to the active bash input: printable text edits the buffer, Enter sends it, Esc clears it, `Ctrl+X` detaches. `Ctrl+X` with no active input focuses the newest running interactive call. Add tests. |
| `apps/tui/src/app/chat/mod.rs` | Add the focus/detach and send helpers; a busy queue or disconnected daemon produces a visible notification. |
| `apps/tui/src/view/chat/overlays.rs`, `apps/tui/src/view/chat.rs` | Render the composer as `bash input` with `Enter send · Ctrl+X detach`, the buffer masked as `•` when secret, and the normal chat draft preserved underneath; size the composer from the visible buffer. |
| `apps/tui/src/view/chat/tool_calls.rs` | Show `interactive · Ctrl+X to answer` on a running interactive bash heading. |
| `apps/tui/src/view/chat/overlays.rs` (help) | List `Ctrl+X` for answering a running bash prompt. |
| `apps/tui/tests/support/terminal_harness.rs`, `apps/tui/tests/terminal_acceptance.rs` | Add a mock-provider scenario whose interactive `bash` prompts, waits for a focused TUI line, and asserts the answer reaches the process. Windows-only suite; unverified here. |
| `docs/agents/interaction-model.md` | Document `chat_agent.input`, the capability, `Ctrl+X`, line mode, and that CLI/GUI cannot answer. |
| `docs/core/security-model.md` | Document the interactive host-terminal boundary: typed input is transient and never stored; programs that echo secrets expose them; host commands remain non-transactional; OCI interactive is not available. |
| `docs/agents/conversational-agent.md` | Add `interactive` to the `bash` contract and explain when to use it. |
| `CHANGELOG.md` | One user-visible line for interactive bash input. |

## Behavior and compatibility

- Without `interactive: true`, every `bash` call keeps today's behavior,
  including closed stdin and the existing streamed output path.
- `bash` adds one optional boolean argument. A model that does not know it keeps
  working; the tool description tells the model to use it for sudo, passwd,
  ssh, `read -p`, and y/n prompts, and to prefer `-y`/`--yes` when no answer is
  needed.
- A turn declares `interactive_input: true` in `chat_agent.start`. The TUI sets
  it; CLI and GUI leave it false (also for older clients, by serde default), so
  an interactive request fails immediately with a clear message instead of
  waiting for a timeout.
- Host mode runs the command in a real PTY, so sudo/passwd/ssh can prompt.
  Output is merged, sanitized (ANSI and carriage-return progress resolved),
  capped, and staged exactly like today's host `bash`. OCI mode returns
  "interactive bash is not available in OCI mode yet" and changes nothing else.
- The TUI marks a running interactive call with `interactive · Ctrl+X to
  answer`. When an interactive `bash` call starts, the composer is
  auto-focused so any key types into the buffer — no prior `Ctrl+X` required.
  `Ctrl+X` toggles: detaches if answering (leaving the command running), or
  focuses the newest running interactive call if none is active. Enter sends
  the line plus the platform terminator; Esc clears the draft. The normal chat
  draft is hidden but preserved.
- Input is line-buffered. That covers password, passphrase, `read`, and
  y/n-followed-by-Enter prompts. A prompt that requires a single raw key still
  needs Enter; raw mode is a follow-up.
- If the last non-empty live output line matches a small case-insensitive
  secret vocabulary (`password`, `passphrase`, `passwd`, `secret`, `token`,
  `api key`, `PIN`, `[sudo]`), the composer renders `•` per character. This is
  cosmetic for the TUI's own buffer; the program's echo setting decides what
  appears in the command's output. sudo/passwd disable echo themselves.
- The daemon never turns the typed line into a `ChatAgentEvent`, never adds it
  to `Transcript`, never writes it to the session store, and never logs it.
  `chat_agent.input` is an additive RPC; it carries `conversation_id` and
  `call_id` so a line reaches only the command that is waiting. `delivered:
  false` means the call already finished, expired, or never existed.
- The command's output, including the visible prompt and **any terminal echo of
  the input**, is still the model-facing tool result. sudo/passwd disable echo
  themselves; a program that deliberately echoes a secret will expose it.
  Users must only answer prompts from commands they trust. Host-mode
  interactive commands can change host state and are not transactional.
- No persisted schema, config key, CLI option, or migration changes. The new
  start-params field is additive and defaults false; the new RPC follows the
  existing release-pair compatibility rules.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A PTY command prints a prompt, receives a fed line, prints the answer, and exits with its code. | unit (Unix) | `process::pty` test runs `bash -c 'read -p "Name? " x; echo "got $x"'`, feeds `Alice\n`, asserts output and exit 0. |
| A PTY command that never exits is killed at the timeout and on cancellation. | unit (Unix) | timeout test asserts `ProcessError::Timeout` and a child that is gone; a drop-guard test asserts the kill flag is set when the future is dropped. |
| ANSI escapes, `\r\n`, and in-place `\r` progress are sanitized in the captured output. | unit | `process::pty` sanitizer test with color, CRLF, and `10%\r100%`. |
| A line reaches only its registered `(conversation, call)`; removal, disconnect, and a full queue return false. | unit | `tools::interactive` registry tests. |
| A host `bash` with `interactive: true` reads a line, stages a file it writes, and returns the output; without the flag stdin is still closed. | unit (Unix) | `workspace_bash` tests using the real host executor and a test sink. |
| Interactive bash is refused in OCI mode and when the turn did not declare the capability. | unit | `workspace_bash` tests assert a clear `ToolResult::Error` and no process run. |
| Old `chat_agent.start` frames decode `interactive_input` as false; the new params/result round-trip; the method string parses. | unit | `protocol` round-trip and old-frame tests. |
| `ChatService::input_agent_tool` delivers to a registered call and returns false for an unknown or finished one. | unit | `daemon::chat` routing test with a registered receiver. |
| `ToolCallMade` marks the call interactive; `Ctrl+X` focuses; Enter queues the right conversation/call/input; detach preserves the chat draft; finish and turn end clear the state. | unit | TUI `update::chat::bash_input` and model/events tests. |
| A secret-looking last line masks the composer; ordinary output does not; the ephemeral buffer is not serialized into transcript entries or the session log, while a program's own echo remains part of its output. | unit | TUI render/model tests; a PTY test with `stty -echo` proves a secret is absent from output when the program suppresses echo. |
| A queued input that the daemon no longer accepts produces a visible notification, not a silent drop. | unit | TUI `DaemonService`/`DaemonHandle` test. |
| The real TUI shows the prompt, accepts a focused line, and the command prints the answer before it exits. | acceptance | Windows terminal-harness scenario added; run on Windows, `NOT RUN` on Linux. |

## Verification

- `cargo test -p koteli-infrastructure process tools`
- `cargo test -p koteli-application daemon::chat`
- `cargo test -p koteli-protocol`
- `cargo test -p koteli-tui` (or the TUI package name from the workspace)
- `cargo test -p koteli-client`
- A manual host run against a scratch daemon and the real TUI: a turn runs a
  `bash` call with `interactive: true` that prompts with `read`, the block shows
  the prompt, `Ctrl+X` focuses, typing and Enter make the command finish, and
  `/export`/the session store contain no typed line. Also try `sudo -v` (or a
  safe password prompt) and confirm the composer masks while the command runs.
- `python .agents/skills/verify-change/scripts/gate.py` (Linux; Windows/GUI
  checks `NOT RUN`).
- `python scripts/check_markdown_links.py` for docs.
- The Windows ConPTY scenario is `NOT RUN` on this host and must be run before
  relying on the real-TUI acceptance result there.

## Risks and rollback

- PTY output differs from pipes: colors, CRLF, terminal-width wrapping, and
  programs that behave differently when stdin is a TTY. Only `interactive:
  true` calls take this path; sanitize before the model sees it.
- A background grandchild can keep the PTY open after the shell exits. The
  runner drains briefly like the existing pipe runner and returns; the
  remaining reader ends when the PTY closes. Document any leak if observed.
- A terminal-mode change by a program can swallow input. The line is still
  written to the PTY; the user can detach and let the timeout end the call.
- The new `portable-pty` edge is already used by the TUI and pinned in
  `Cargo.lock`; it is blocking, so the runner uses `spawn_blocking` and a
  bounded channel.
- Security: a model-initiated prompt can ask for anything. The user still
  chooses to type; risk confirmation still applies to sudo/passwd on host.
  The daemon never persists or logs the line, and the TUI masks its own buffer.
  A program that echoes a secret is outside that guarantee.
- Rollback: remove the `interactive` arm, the RPC, and the TUI state; the
  existing `bash` path is untouched and still compiles. The dependency edge can
  be dropped with the runner.

## Approvals needed

- New production dependency: `portable-pty = "0.9"` in
  `koteli-infrastructure` (already a TUI dependency; no new crate version).
- Wire/API change: new `chat_agent.input` RPC, additive
  `ChatAgentStartParams.interactive_input`, and the optional `bash`
  `interactive` argument.
- Security-boundary change: host PTY input and secret-prompt handling, as
  described above.
- No file deletions or renames, no persisted schema, no config key, no
  migration guide.

## Progress log

- 2026-11-08 — Drafted the plan. Approved by user with expanded scope: OCI
  interactive support added as non-goal (clear error), click-to-focus on bash
  output block, Alter Zero's `bashsend`/`bashwait`/`bashkill` session model
  referenced for the follow-up design.
- 2026-11-09 — Follow-up: auto-focus the composer when an interactive `bash`
  call starts (any key types into the buffer), and make `Ctrl+X` toggle
  (detach if answering, focus the newest running interactive call otherwise).
  Added `ToolActionState::running_interactive`, `find_running_interactive_call`,
  and tests (`ctrl_x_focuses...`, `ctrl_x_toggles...`, `interactive_bash_call_auto_focuses...`).
- 2026-11-08 — Implemented: `portable-pty` dependency in `koteli-infrastructure`;
  PTY runner in `process/pty.rs`; `run_shell_interactive_streaming` in
  `process.rs`; `InteractiveInputs` registry in `tools/interactive.rs`;
  `interactive` argument on `bash` in `workspace_bash.rs`; `InteractiveTurn`
  threading through `chat_tools/mod.rs`; `ChatService::input_agent_tool` and
  `interactive_inputs` registry in `daemon/chat.rs`; `ChatAgentInputParams`/
  `ChatAgentInputResult` + `interactive_input` start-param in `protocol`;
  `RpcMethod::ChatAgentInput` in `method.rs`; `chat_agent_input` in client;
  kotelid handler + dispatch; TUI `send_agent_input`, `DaemonCommand::ChatInput`,
  `ChatInput` service command; `interactive` flag on `ToolActionState::Running`;
  ephemeral `interactive_call_id`/`interactive_buffer`/`interactive_masked`
  state on `ChatModel`; key routing in `update/chat/bash_input.rs`; composer
  rendering with masking in `view/chat/overlays.rs` and `view/chat.rs`;
  interactive hint in `view/chat/tool_calls.rs`. CLI/GUI set
  `interactive_input: false`. All 23 test suites pass; fmt/clippy clean;
  markdown links verified.
