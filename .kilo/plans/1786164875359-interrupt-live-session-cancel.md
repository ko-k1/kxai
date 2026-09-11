# Plan: Fix interrupt of a remotely-observed live chat session

## Problem

When a TUI **observes a live session authored by another TUI**, pressing esc to
interrupt does not actually stop the agent. `ChatModel::interrupt`
(`apps/tui/src/model/chat/events.rs:94`) only calls `task_handle.abort()` on the
*local* `follow_live_conversation` observation task and marks the local chat as
interrupted. No packet is sent to the daemon that is running the provider.

Consequences (matches the report):
1. The daemon session stays `ChatSessionStatus::Running`.
2. `App::monitor_focused_live_chat` (`apps/tui/src/app/chat.rs:603`) re-queues an
   observation every ~1s for the still-running session; `poll_live_chat_observations`
   re-attaches and re-runs `observe_remote_turn`, re-emitting
   `"Attached to live session from another TUI."` on `apps/tui/src/app/chat.rs:657`
   → the "many notifications".
3. The provider keeps running until it naturally finishes; interrupt does not stop it.

## Root cause

There is no protocol method to cancel a daemon-owned chat session. The only
cancellation RPC is task-scoped (`cancel_task`), but chat sessions run in
`ChatService` (`crates/application/src/daemon/chat.rs`), independent of the task
runtime, and expose no stop path.

## Design

Add a client→daemon interrupt/cancel packet for chat sessions and invoke it from
the observing TUI on interrupt. Cancel by **conversation_id** (robust to session
rotation in `follow_live_conversation`) and resolve server-side, mirroring
`chat_session.resolve`.

### Data flow

```
TUI (observing) esc pressed
  -> update/chat.rs -> App::interrupt_focused_chat()
       -> chat_model.remote_observation? 
            -> spawn cancel_live_conversation(endpoint, conversation_id)  // fire-and-forget
            -> chat_model.set_live_observation_interrupted(true)   // suppress re-queue
       -> chat.interrupt()   // abort local observe task, mark local interrupted
  -> kxaid: chat_session.cancel(conversation_id)
       -> ChatService::cancel_session(conversation_id)
            -> resolve conversation_id -> session
            -> abort stored JoinHandle; publish terminal ChatFailure("interrupted")
       -> attached observers' attach() returns the failure -> follow_live_conversation -> ChatEvent::Error
```

## Decisions (recommended)

- D1: New RPC `RpcMethod::ChatSessionCancel` -> `"chat_session.cancel"`.
  Params: new `ChatSessionCancelParams { conversation_id: String }` (dedicated struct,
  not reusing `ChatSessionResolveParams`, for clarity). Result: new
  `ChatSessionCancelledResult { cancelled: bool }`.
  - Alt considered: cancel by daemon `session_id` captured on `LiveChatObservation`.
    Rejected: session rotates mid-turn in `follow_live_conversation` (line 309), so
    a captured id can be stale by interrupt time. conversation_id is stable.
- D2: `ChatService` tracks the spawned `JoinHandle` per session (add to `ChatSession`).
  `start_session` currently drops the handle (`crates/application/src/daemon/chat.rs:162`).
  Store it via a new `ChatSession::store_task(handle)` called right after `tokio::spawn`.
- D3: Daemon `cancel_session` is idempotent: NotFound or already-terminal -> return
  `Ok(cancelled: false)`; otherwise abort the handle and publish a terminal failure.
  `ChatSession::finish` becomes idempotent via `status` AtomicU8 `compare_exchange`
  (only the first call to 0->terminal publishes; prevents double Terminal on the
  abort/natural-completion race).
- D4: Terminal failure representation: use `ChatFailure::invalid("chat session interrupted")`.
  This surfaces as `ChatEvent::Error` to *other* observers. The observing TUI that
  initiated the cancel also calls `chat.interrupt()` locally so it renders the familiar
  `"...|interrupted"` footer entry (line 137), matching local-interrupt UX.
- D5: Suppress the 1s re-queue churn: new `ChatModel::live_observation_interrupted: bool`,
  set true in `interrupt()` when `remote_observation`, skipped by
  `monitor_focused_live_chat`, cleared when a fresh observation begins or a new turn
  starts (`observe_remote_turn`, `start_processing`, `switch_agent`, `reset_chat_state`).
- D6: TUI cancel is best-effort/fire-and-forget (detached `tokio::spawn` via
  `crate::daemon::cancel_live_conversation`, mirroring `observe_live_conversation`'s
  socket-per-request pattern). Log and ignore results; the local `interrupt()` is the
  source of truth for the local view.

## Tasks (ordered)

### 1. Protocol layer
- `crates/protocol/src/method.rs`: add `ChatSessionCancel` variant; `as_str()` ->
  `"chat_session.cancel"`; `FromStr` arm; add to the round-trip test list.
- `crates/shared/src/protocol/chat.rs`: add `ChatSessionCancelParams { conversation_id }`
  and `ChatSessionCancelledResult { cancelled: bool }`. (Re-exported by `kxai_protocol`.)

### 2. Daemon application layer
- `crates/application/src/daemon/chat.rs`:
  - Add `task: Mutex<Option<tokio::task::JoinHandle<()>>>` to `ChatSession`.
  - After `tokio::spawn` in `start_session`, store the handle (`session.store_task(handle)`
    or set the field). The spawn closure must NOT call `session.finish` twice — keep as is;
    `cancel` will call `finish` only if not already terminal.
  - Make `ChatSession::finish` idempotent: guard with `status.compare_exchange(0, value)`.
    Return existing terminal if already set.
  - Add `ChatService::cancel_session(conversation_id: &str) -> Result<ChatSessionCancelledResult, ChatSessionError>`:
    lookup via `conversation_sessions`; NotFound/idempotent Ok(false) when absent or
    already terminal; otherwise abort handle + `session.finish(Err(interrupted_failure))`.
  - Add `ChatSessionError::Cancelled` if needed for the handler (or map NotFound to 404 and
    let the client ignore; recommend idempotent Ok(false)).
  - Add unit tests: cancel aborts a running task and publishes failure; cancel on
    terminal session is idempotent; attached observer sees the failure.

### 3. Daemon transport handler
- `apps/kxaid/src/handler/chat.rs`: add `cancel_session(request, service)` -> parse
  `ChatSessionCancelParams`, call `service.cancel_session`, map error via
  `session_error_response` (NotFound -> 404; caller ignores).
- `apps/kxaid/src/handler/dispatch.rs`: add
  `Ok(RpcMethod::ChatSessionCancel) => chat::cancel_session(request, state.chat()).await`.

### 4. Client layer
- `crates/client/src/client.rs`: add
  `pub async fn chat_session_cancel(&mut self, conversation_id: impl Into<String>) -> Result<ChatSessionCancelledResult, ClientError>`
  using `self.call(RpcMethod::ChatSessionCancel, ChatSessionCancelParams{...})`.
  Import `ChatSessionCancelledResult` / `ChatSessionCancelParams`.
- Add a wire-format test (mock daemon asserts method=`chat_session.cancel` and params).

### 5. TUI: send cancel + suppress re-observation
- `apps/tui/src/daemon/chat.rs`: add `pub(crate) async fn cancel_live_conversation(endpoint, conversation_id) -> Result<ChatSessionCancelledResult, String>`
  (open socket via `DaemonClient::connect_endpoint` + `chat_session_cancel`, like
  `observe_live_conversation`).
- `apps/tui/src/model/chat/mod.rs`:
  - Add field `live_observation_interrupted: bool` (init `false`).
  - Add `pub(crate) fn conversation_id(&self) -> Option<&str>` accessor (field is private).
- `apps/tui/src/model/chat/events.rs`:
  - In `interrupt()`: when `self.remote_observation`, the caller-side cancel is triggered
    by the App layer BEFORE abort; set `self.live_observation_interrupted = true`.
  - Clear the flag in: `observe_remote_turn`, `start_processing`, `switch_agent`,
    `reset_chat_state` (or `finish_pending_response`).
  - Add a unit test: interrupting a remote observation sets the flag.
- `apps/tui/src/app/chat.rs`:
  - Add `App::interrupt_focused_chat(&mut self)`: if focused chat is `remote_observation`
    and an endpoint + conversation_id are present, spawn `cancel_live_conversation`
    (detached), set `live_observation_interrupted = true`, then call `chat.interrupt()`.
    If not remote, just `chat.interrupt()`.
  - In `monitor_focused_live_chat`: skip `queue_live_chat_observation` when
    `tab.chat.live_observation_interrupted` is true (and don't insert the 1s check
    sentinel). Re-enable only after it's cleared (new observation / new turn).
- `apps/tui/src/update/chat.rs`: in the `KeyCode::Esc if chat.agent_busy && chat.is_interrupt_armed()`
  arm, replace `chat.interrupt()` with `app.interrupt_focused_chat()` (returns bool same as before).
  - Borrow note: read `should_interrupt` from `chat` first, then call the App method to
    avoid double-borrowing `app`.

### 6. Cleanup of observation wiring
- `apps/tui/src/app/chat.rs` `poll_live_chat_observations`: when an observation errors with
  NotFound/terminal on the daemon, clear `live_observation_interrupted` only on a genuine
  new attach; otherwise leave it set. (Defers to D5.)

## Out of scope (noted)

- The **authoring** TUI also uses `DaemonChatBackend` whose agent loop is local but whose
  provider stream runs on the daemon; local `interrupt()` aborts the local loop but does
  not cancel the daemon stream. This fix focuses on the reported remote-observation bug;
  the same `chat_session.cancel` could be wired into the authoring interrupt path later.
- HTTP transport: `chat_session.cancel` is a request/response (non-streaming) method; it is
  routed through regular `dispatch` (not `handle_connection` streaming arms), consistent
  with `chat_session.get`/`resolve`.
- Provider-level cancellation (signal provider to stop mid-request) is not attempted; we
  abort the daemon task, which drops/abandons the provider request. Document as a risk.

## Risks / caveats

- Aborting the daemon `JoinHandle` may leave a provider HTTP request in flight if the
  provider client is not cancel-safe; acceptable for an interrupt. Validate providers
  used in tests don't panic on drop.
- Race: daemon run task finishes naturally just as `cancel` aborts. `finish` idempotency
  (D3) prevents double-publish.
- After cancel, the authoring TUI (the session owner) still sees its local agent loop
  finish/abort; it may attempt to write a terminal message. The session's terminal state
  is fixed; re-publish is a no-op.
- The fire-and-forget cancel from the TUI cannot report failure to the user; it is
  best-effort. The local `interrupt()` still produces the local "interrupted" view so the
  UX is responsive regardless of daemon reachability.

## Validation

- Unit: `ChatService::cancel_session` aborts + publishes failure; idempotent for
  NotFound/terminal (new tests in `crates/application/src/daemon/chat.rs`).
- Unit: client `chat_session_cancel` sends `chat_session.cancel` with correct params
  (`crates/client/src/client.rs`).
- Unit: method round-trip for `ChatSessionCancel` (`crates/protocol/src/method.rs`).
- Unit: `ChatModel::interrupt()` sets `live_observation_interrupted` for remote
  observation (`apps/tui/src/model/chat/events.rs`).
- Unit: `App::interrupt_focused_chat` spawns cancel only when `remote_observation`
  (`apps/tui/src/app/chat.rs`).
- Acceptance: extend the live-session scenario so a second TUI can interrupt the observed
  session and the daemon session terminates. Reuse `terminal_harness` + `DaemonHarness`
  (`apps/tui/tests/terminal_acceptance.rs` + `tests/support/terminal_harness.rs`).
- `cargo test -p kxai-protocol -p kxai-application -p kxai-client -p kxai-tui` and
  `cargo clippy --workspace`. Run from repo root `/home/koki/src/kxai`.
