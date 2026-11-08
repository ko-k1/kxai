# Bash Tool Block: Live Log and Folded Preview

Status: complete — 2026-11-06

## Goal

A running `bash` call starts as one heading line, grows into a compact block
showing at most four rows of live output as the command writes, and can be
expanded to the full log. When it finishes, the block keeps a four-row preview
with an expand hint instead of dumping a long command or Python result into the
transcript.

## Scope

- In: daemon streaming of `bash` output, the additive wire event carrying the
  live tail, TUI state and rendering for `bash` tool calls, the expand/collapse
  interaction, docs, and focused tests.
- Out: interactive password/stdin input (slice 2, described below), `grep_code`
  and `search_files` rendering, operator command tools, the
  bottom interactive shell pane, the GUI, PTY allocation, persisted-session
  format changes.

Historical `run_command` entries (old sessions, not a live chat tool) use the
same command block; they are folded with `bash` so a restored transcript does
not dump a long result.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/tool.rs` | Add `ToolOutputStream` and an object-safe `ToolOutputSink`; add `Tool::invoke_streaming` with a default that calls `invoke`, so existing tools are untouched. |
| `crates/core/src/chat.rs` | Add display-only `ChatEvent::ToolOutput { id, text, total_lines }`; implement the sink that keeps a bounded tail, coalesces updates, and flushes on finish; expose it through `ToolLoopObserver`. |
| `crates/core/src/tool_loop.rs` | Ask the observer for a sink per call, pass it through `timed_call`, finish it after the tool returns, and keep concurrent shared calls independent by call id. |
| `crates/infrastructure/src/process.rs` | Let `run_bounded_output` feed stdout/stderr chunks to an optional sink, with a tick that flushes delayed output; keep the existing non-streaming entry points unchanged. |
| `crates/infrastructure/src/process/oci.rs` | Pass the sink through `run_in_container` so OCI `bash` calls stream the same way. |
| `crates/infrastructure/src/tools/workspace_bash.rs` | Override `invoke_streaming` and run the command through the streaming process path; `call` keeps the non-streaming path. |
| `crates/protocol/src/agent_loop.rs` | Add the additively-decoded `ChatAgentEvent::ToolOutput` wire variant and a round-trip fixture. |
| `crates/application/src/protocol_conversion.rs` | Convert the new event both ways; daemon turns forward it and clients render it. |
| `apps/tui/src/model/chat/entry.rs` | Extend `ToolActionState::Running` with the live tail, total line count, and an expanded flag; initialize it empty. |
| `apps/tui/src/model/chat/events.rs` | Apply `ToolOutput` to the matching running call, keep the newest tail, refresh the scroll, and ignore it when no call matches. |
| `apps/tui/src/model/chat/mod.rs` | Let `toggle_details` and `toggle_all_details` expand a running call whose live tail is non-empty. |
| `apps/tui/src/view/chat/tool_calls.rs` | Render the `bash` block: one line with no output; four live rows plus an expand hint when output arrives; full output when expanded; finished output keeps a four-row preview; hidden-row counts; only bash changes. |
| `apps/tui/src/view/chat.rs` | Include the live tail and expanded state in the render-cache key and let a running bash heading/toggle be clickable. |
| `docs/agents/interaction-model.md` | Describe the block’s shape, live tail, expand behavior, and that other tools are unchanged. |
| `docs/agents/conversational-agent.md` | Document the display-only live-output event and its bounded/replay behavior. |
| `apps/tui/tests/support/terminal_harness.rs` | Add a mock-provider scenario that runs a slow `bash` command and proves output is visible before the command finishes. |

## Behavior and compatibility

- A running `bash` call with no output keeps today’s single heading line.
- The first output makes the block appear. While running it shows the newest
  four wrapped display rows (the tail), because that is what is moving; a
  `… +N rows · show more` row appears when rows are hidden.
- Expanding shows the full live tail and a `show less` row. Expanding is the
  existing click-on-heading / click-on-toggle interaction, extended to running
  calls.
- A finished `bash` call shows the first four display rows of its output (the
  head), the same hidden-row hint, and expands to the full output. A call with
  no output stays one line.
- The display strips the `exit code:`, `stdout:`, and `stderr:` frame from the
  finished block; stderr keeps its error color. The model still receives the
  framed result unchanged.
- The live tail is display-only: it never enters conversation history, the
  model’s context, the persisted transcript, or token counts. The final
  `ToolSuccess` output remains the single source of truth.
- The wire event is additive (`ToolOutput`), like `ToolProgress` before it.
  Daemon and client ship together; an older daemon never sends it and an older
  client would not decode it, which the existing wire-compatibility rules cover
  for this release pair. No persisted schema or CLI option changes.
- `crates/core` gains a default trait method, so existing external `Tool`
  implementations keep compiling.
- The live snapshot is capped at 64 KiB and sent at most every 200 ms; a full
  event channel drops a snapshot rather than blocking the command, and the next
  tick or the finish flush recovers the current tail. The session replay keeps
  only the newest tail per call: a newer snapshot (or the call's final result)
  blanks the text of the superseded ones while preserving their cursors, so
  4 096 live snapshots cannot pin hundreds of MiB for a late attachment.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| The sink keeps only the newest tail, counts all lines, emits on the tick, and flushes on finish. | unit | Core sink test with several chunks and a forced tick / a finish without a tick. |
| A tool that does not override `invoke_streaming` still runs and returns its normal result. | unit | Default-method test in `crates/core/src/tool.rs`. |
| `bash` sends stdout/stderr chunks while the command runs, and still returns the complete bounded output. | unit | `run_bounded_output` test with a real shell and a sink recording chunks. |
| The daemon forwards `ToolOutput` and the client converts it back unchanged. | unit | Protocol round-trip and `protocol_conversion` both-direction tests. |
| A live update attaches to the running call by id, leaves the final result intact, and does not attach to a finished or missing call. | unit | TUI `events.rs` tests. |
| No output renders one line; four live rows render the tail plus the hint; expanding renders the whole tail; a finished call renders a four-row head. | unit | `tool_calls.rs` layout tests with `Running` and `Finished` states. |
| Non-bash tools keep their existing collapsed/expanded rendering. | unit | Existing tool-call layout cases plus one explicit non-bash preview check. |
| A slow command’s first output reaches the real TUI before the command exits. | acceptance | Terminal harness mock-provider scenario: `PHASE11_LIVE_BASH` prints `PHASE11_LIVE`, sleeps, prints `PHASE11_DONE`; wait for `PHASE11_LIVE`, then assert `PHASE11_DONE` is not yet rendered. |

## Verification

- `cargo test -p koteli-core tool`
- `cargo test -p koteli-infrastructure process`
- `cargo test -p koteli-application protocol_conversion`
- `cargo test -p koteli-tui` (or the TUI package name from the workspace)
- The terminal harness acceptance test above.
- `python .agents/skills/verify-change/scripts/gate.py`
- `python scripts/check_markdown_links.py` for the docs changes.
- A manual TUI run against a scratch daemon showing a slow command stream and
  expand/collapse, since a terminal capture alone does not prove the interaction
  feels right.

## Risks and rollback

- Streaming noise and replay pressure: bounded snapshot, 200 ms coalescing,
  `try_send`, and a 64 KiB tail cap. If it still floods, lengthen the interval
  before touching the replay capacity.
- Redraw cost: only the affected entry’s cache key changes; collapsed previews
  are four rows, and expanded output is plain wrapped text rather than
  syntax-highlighted code.
- Scroll jumps: live updates follow the same `scroll_to_end` path as existing
  tool progress, so a user who scrolled up may be pulled down. If that is
  reported, the follow-up is to respect `auto_scroll` like token streaming.
- Rollback: remove the `ToolOutput` arm and the sink wiring; the default
  `invoke_streaming` keeps every tool working, and the TUI falls back to the
  current heading-only running state.

## Approvals needed

- The additive wire event is a protocol change; this plan records it. No new
  production dependencies, no file deletions or renames, no persisted schemas,
  no migration guide.
- Slice 2 (interactive input) will need approval for a PTY dependency in the
  daemon and a new input RPC; it is not part of this change.

## Next slice (not implemented here)

The user-typed interactive block: run `bash` under a PTY, keep a bounded stdin
channel, let the TUI type into the running block when a prompt is detected, mask
password input, and never put typed keys in the model context or session log.
It needs a new `chat_agent.input` RPC, a daemon-held input registry keyed by
call id, prompt detection, and a PTY dependency. It will get its own plan and
approval before code.

## Progress log

- 2026-11-06 — Plan drafted from the current `WorkspaceBash`, core tool loop,
  protocol conversion, and TUI tool-call renderer. No code changed yet.
- 2026-11-06 — Implemented the streaming sink and wire event, the process/OCI
  streaming path, bash's `invoke_streaming`, TUI live-tail state, and the
  folded command block. Focused unit tests and the full gate pass. The Windows
  terminal acceptance scenario is added but unverified on this Linux host;
  run it on Windows before relying on the real-TUI live check.
- 2026-11-07 — Review fixes: sanitize the live tail like the finished result,
  keep a frame-only result to one heading line, use a distinct acceptance
  marker, label hidden rows, show `show less` for a short expanded block, split
  the UTF-8 carry per stream, and cover the running block with unit tests.
- 2026-11-07 — Follow-up review fixes: retain only the newest live tail per
  call in session replay (blank superseded snapshot text, cursors unchanged),
  keep the tail non-empty when trimming a long line that ends past the cap, and
  materialize preview cells only for the rows a folded block shows.
