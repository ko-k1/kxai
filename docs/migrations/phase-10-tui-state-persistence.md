# Phase 10 TUI state and persistence migration

Status: **Current migration contract** as of 2026-07-26.

Date: 2026-07-26

Phase 10 implementation, automated verification, and the Windows interactive
terminal matrix are complete. This phase separates the TUI's state/effect and
I/O ownership, replaces obsolete compaction prototypes, introduces a versioned
recoverable session store, bounds cross-package chat delivery, and removes
frame-derived state from domain models. It does not change keybindings or add a
new compaction feature.

## State and update flow

`App` no longer owns one flat collection of unrelated fields. State is grouped
under explicit owners:

- `ConnectionState`: daemon handle, endpoint, connection attempt, manual
  connection form, and connection status;
- `TaskWorkspaceState`: task/graph model, submit form, and task token usage;
- `ChatWorkspaceState`: tabs and owned pending compactions;
- `SessionState`: project directory and session store;
- `OverlayState`: status-bar preferences;
- `ShellWorkspaceState`: PTY sessions and the active session;
- `RenderState`: animation phase, per-pane transcript/tool caches, overlay and
  input geometry, detail-scroll adjustments, and workspace tab/pane hit areas.

Disconnected, manual-connect, task, graph, and submit keys now map to an
`Action`. The pure reducer mutates state and returns typed `Effect` values.
The dispatcher is the only layer in that path that starts connections, opens
chat, or sends daemon commands. Reducer tests do not require a terminal or a
daemon.

## Owned services and bounded work

The TUI daemon adapter owns one service task. Its command mailbox is bounded
to 32 items and its result/event mailbox to 512 items. Cancel, retry, submit,
refresh, status refresh, task refresh, event forwarding, disconnect, and
command failure all cross this boundary as typed values. Dropping the daemon
handle aborts the service task.

Connection attempts and compactions use abort-on-drop tasks. Closing a chat
tab removes its pending compaction, and dropping a `ChatModel` aborts its
active agent turn.

Shell PTY input uses a bounded 256-item queue. Reader, writer, and process-wait
threads are retained by `ShellSession`; dropping the session cancels input,
kills the child when necessary, closes the PTY master, and joins the workers.
Queue saturation is shown in chat rather than silently blocking the UI.

Cross-package chat delivery is bounded. `CHAT_EVENT_CHANNEL_CAPACITY` is 256
and `CHAT_STREAM_CHANNEL_CAPACITY` is 64. Core chat events, sampling-provider
deltas, application/daemon forwarding, client streams, agents, CLI, and TUI
all use `tokio::sync::mpsc::Sender`/`Receiver`.

Provider parsers use a synchronous `try_send_stream_delta` policy where their
parser callbacks cannot await:

- a full stream buffer returns `ChatStreamSaturated`;
- a closed presentation receiver is ignored so final RPC completion remains
  authoritative.

The GPUI `EventFrame` queue remains unbounded intentionally until Phase 11,
which owns GUI event forwarding and retained-history limits.

## Render and immutable-view boundaries

`ChatEntry`, `ToolActionState`, and `ChatWorkspace` no longer retain cached
ratatui lines, tool headings, toggle rectangles, tab rectangles, pane
rectangles, or hover state. `ChatPaneRenderState` and
`ChatWorkspaceRenderState` own those frame-derived values, and
`ChatWorkspace::layout` is immutable. Spatial focus receives the current pane
rectangles explicitly.

Views consume immutable `SessionCatalogView` data rather than `SessionStore`.
Shell rendering consumes `ShellRenderSnapshot` rather than a live
`ShellSession`; terminal mutation happens before drawing. Theme loading moved
from `view/theme.rs` to the executable-level `theme.rs`, and `/init`
filesystem work moved to app/config composition. Production model, update,
and view code performs no direct filesystem I/O.

## Session format version 1

The index is now an object instead of a bare array:

```json
{
  "version": 1,
  "sessions": []
}
```

Each `messages.jsonl` line is a versioned envelope:

```json
{"version":1,"stored":{"timestamp":"...","message":{},"agent":"Ask","model":"...","token_usage":0}}
```

New compaction archives are structured JSON documents with version, session
identity, counts, agent/model, cumulative usage, telemetry, compaction record,
and removed messages. Existing raw `.jsonl` archives are preserved unchanged.

## Turn footers and retry sidecar

Each session directory may additionally contain:

- `footers.jsonl`: one versioned `{"version":1,"footer":{...}}` line per
  completed turn, with the agent name, model, elapsed text, optional status
  (`interrupted` / `error: ...`), and the raw `messages.jsonl` count the
  footer follows (`after_message_count`). Footers render as the
  `Agent · model · elapsed[ · status]` transcript marker and are re-emitted
  on session load (anchors at or below `compact_head` are dropped; anchors
  past the end clamp to the transcript end so a marker is never lost).
- `pending_retry.json`: a single-slot versioned
  `{"version":1,"retry":{"messages":[...],"retry_allowed":bool}}` document
  holding an interrupted/failed turn's prepared messages. It survives any
  number of close/reopen cycles until a later turn completes or a new turn
  abandons it, at which point it is cleared back to `retry: null`. Older
  documents without `retry_allowed` load as retry-allowed; missing, empty,
  or corrupt sidecars load as absent without failing session load.

Interrupted prompts also merge into `messages.jsonl` as plain history at
interrupt time, so later turns complete around them in order. Placeholder
pruning never removes a session holding footers or a staged retry, and
newly created sessions fall back to the staged retry prompt for their title
when the queued input was already consumed.

Startup dual-reads the old bare index, unversioned `StoredMessage` lines, and
legacy `{role,content,...}` lines. Successful startup rewrites the index and
message log to version 1 without changing compact head, token usage,
telemetry, auto-compaction override, compaction metadata, or visible messages.
Unsupported future versions and malformed non-empty lines fail explicitly
instead of being silently skipped.

## Transaction and recovery behavior

Appending a message commits the new message log and index together.
Compaction commits its archive, replacement message log, and index together.
Each transaction:

1. writes and synchronizes uniquely named stage files;
2. writes and commits a versioned manifest;
3. atomically replaces each target;
4. removes the completed transaction.

On Windows, replacement uses `MoveFileExW` with replacement and write-through
flags. On startup, committed partial transactions are replayed
idempotently; staging directories without a committed manifest are removed.
Manifest and stage names are validated against path traversal.

The old fixed `sessions.json.tmp` file is still recovered for compatibility:
a valid temporary index replaces a missing destination, but is discarded when
the destination is already valid.

## Removed production prototypes

The uncalled crusher, router, CCR, auto-tune, offload, progressive, skeleton,
reformat, safety, precall, conservative, dedup, and experimental algorithm
modules are no longer part of the production TUI. The retained compaction path
is whole-turn splitting, token estimation, LLM summary, shrink validation,
structured local fallback, archive, and transactional persistence.

The unused learning-log prototype and obsolete markdown/lint allowances were
also removed. The compactor prompt no longer invents CCR/offload markers.

## Compatibility

User keybindings, task/graph behavior, chat profiles, confirmation behavior,
shell interaction, and theme selection are unchanged.

The on-disk write format changes immediately to version 1. Old data is
migrated automatically on a successful load. Operators should still back up
`.kxai/session/` before downgrading: older binaries do not understand the new
index and message envelopes. Failed or future-version migrations leave source
files in place and return an error.

## Breaking Rust API changes

Breaking refactor changes are intentional in this phase:

- chat backend, sampling backend, client stream, daemon forwarding, and agent
  event APIs accept bounded `mpsc::Sender`/`Receiver` types instead of
  `UnboundedSender`/`UnboundedReceiver`;
- consumers must receive concurrently with producers when a turn may emit
  more than the configured capacity;
- compaction persistence accepts one cohesive `CompactionWrite` request;
- the TUI theme module path is `crate::theme`, not `crate::view::theme`;
- workspace spatial focus receives current pane geometry explicitly.

These changes do not alter the daemon wire format. The persisted session
format change and downgrade caution are described above.

## Verification

This checkpoint passes on the current Windows toolchain:

- `cargo test -p kxai-tui --all-targets` — 253 passed and 3 ignored
  acceptance tests across 2 suites;
- `cargo test --workspace` — 624 passed and 3 ignored acceptance tests across
  26 suites;
- `cargo check --workspace --all-targets`;
- `cargo clippy --workspace --all-targets -- -D warnings`;
- `cargo fmt --all -- --check`;
- `python scripts/check_dependency_boundaries.py`;
- `git diff --check`.

Cargo reports only the upstream future-incompatibility notice for
`proc-macro-error2 v2.0.1`.

## Interactive terminal gate

Signed off on the current Windows terminal with:

```powershell
cargo build -p kxaid
cargo test -p kxai-tui --test terminal_acceptance -- --ignored --nocapture --test-threads=1
```

All three Windows ConPTY scenarios pass:

- disconnected discovery, manual-connect input, 64×20 and 100×30 resize,
  offline chat, theme picker, supported `q` exit, alternate-screen entry, and
  primary-screen restoration;
- project endpoint discovery, task create/list/detail/terminal-cancel
  rejection/retry, graph collapse/expand and live output, bounded daemon chat,
  manual and automatic compaction, session search/create/resume/delete,
  embedded PowerShell input/resize/exit, daemon loss/restart/reconnect, and
  clean restoration;
- controlled local OpenAI-compatible streaming for positive in-flight task
  cancellation and retry cancellation, destructive tool confirmation/denial,
  double-Escape stream interruption, post-interrupt recovery, and clean
  restoration.

The test server and daemon use unique loopback ports, isolated temporary
projects, isolated Windows app-data, and an explicit Windows PowerShell
executable. No provider credentials or external network service are required.
The harness answers terminal cursor-position reports and records a lossy screen
and raw-output diagnostic on failure.

Phase 11 GUI queue/history work is explicitly excluded from this gate.
