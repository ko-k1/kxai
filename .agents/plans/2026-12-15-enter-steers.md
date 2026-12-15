# Enter steers into the running turn

Status: complete — 2026-12-15 (S1 #742, S2 stacked on it)

## Goal

A message typed in the TUI while a turn runs joins that turn: the model reads
it at its next model call (after the current tool batch), or right after its
final answer, which then goes on to answer it in the same turn. The
end-of-turn queue of #741 stays as the fallback wherever steering cannot
happen.

## Scope

- In: the core tool loop and chat agent; the protocol (`session.steer`, an
  opt-in `message_joined` event, a `turn_steering` status feature); the
  client; the daemon chat service and handler; the TUI key path, queued strip,
  and transcript; docs.
- Out: steering from `koteli-cli chat` (its input box stays closed during a
  turn), the GUI, the web client, and HTTP; interrupting a running tool (a long
  `bash` finishes first, as in Codex); taking back a message once it is sent
  to steer.

## Decisions (user, 2026-12-15)

- Option A: Enter steers; the #741 queue is the fallback.
- A running delegated task keeps receiving the message first (I-063 task
  injection and its control words); only a message no task takes joins the
  chat turn.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/tool_loop.rs` | A defaulted observer hook `take_joined_messages(answered)`: drained before each model call; after a final answer, a non-empty drain makes the loop go on. Workers keep the empty default. |
| `crates/core/src/chat.rs` | `TurnInbox` beside `TurnStop`/`TurnProgress` (`ConversationalAgent::inbox_handle()`): entries with a client-chosen id, the message's `ChatMessage`s, and the sender. The chat observer drains it and emits `ChatEvent::MessageJoined { id, messages, by }`. The inbox opens as a turn starts and closes atomically when the loop ends, so a late steer is refused, not lost. A turn rolled back before any tool call adds its joined messages to its retry's `prepared`. |
| `crates/protocol/src/{method.rs, conversation.rs, agent_loop.rs, status.rs}` | `session.steer` `{session_id, id, messages}` → `{joined_task?}`; `ChatAgentEvent::MessageJoined { id, messages, by_client }` behind `EVENT_MESSAGE_JOINED`; `TURN_STEERING` feature. |
| `crates/protocol/tests/compatibility.rs` | Golden fixtures for the method, params, result, event, opt-in name, and feature. |
| `crates/client/src/client.rs` | `session_steer(...)` and the `turn_steering` feature flag. |
| `crates/application/src/protocol_conversion.rs` | The event between core and wire. |
| `crates/application/src/daemon/chat.rs`, `chat/session.rs`, `chat/agent.rs` | The session stores the inbox as it stores the stop handle. `steer()`: task injection first, else the running turn's inbox; no running turn or a closed inbox refuses, and never starts a turn. `MessageJoined` names its sender. |
| `crates/application/src/daemon/chat/session_store.rs` | Each joined message joins the running turn's stored replay (existing `failed_turn` field, no schema change). |
| `crates/application/src/daemon/application.rs` | Advertise `TURN_STEERING`. |
| `apps/kotelid/src/handler/{dispatch.rs, conversation.rs}` | Route `session.steer`. |
| `apps/cli/src/…`, `apps/gui/src/model.rs` | Ignore arms where the compiler needs them; neither opts in. |
| `apps/tui/src/daemon/chat.rs` | Attach with `EVENT_MESSAGE_JOINED`; relay it. |
| `apps/tui/src/app/chat/steer.rs` (new), `turn.rs`, `update/chat.rs` | Enter while busy on a steering daemon, not compacting, sends `session.steer`; a refusal keeps the message queued. |
| `apps/tui/src/model/chat/{queue.rs, events.rs}` | Strip entries are queued or steering(id). A joined message renders as a separator and prompt in place, as a reopened session renders it. At turn end unjoined steering re-queues; on failure or interrupt it returns to the composer. `↑` edits only queued entries. |
| `apps/tui/src/view/chat/queue.rs` | Steering rows read `↳ steering  <text>`, no `↑ edit`. |
| `docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`, `docs/semantic/interaction-routing.md`, `CHANGELOG.md` | Mid-turn messages, the method, event, feature, TUI keys, and injection's precedence. |

## Behavior and compatibility

Additive wire only: an older daemon answers `MethodNotFound` and the TUI
queues as in #741; older clients never opt in to the event; `session.send` is
unchanged and still `Conflict` mid-turn. No persisted schema change. Reference
harnesses: Codex (Enter steers, a running step finishes first), pi (`steer`
after the current tool calls), Claude Code (folds at tool boundaries; open
issues report derailing), opencode (end of turn, #741).

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A message steered during a tool call is in the next request, after the tool result | core unit, scripted backend | request holds it / pushed after the end: refused, never sent |
| A message steered during the final answer is answered in the same turn | core unit | two answers, one turn / an empty inbox ends after one |
| Rolled back before any tool call: the retry replays joined messages | core unit | `prepared` holds them / no joins: unchanged |
| A stopped turn that kept work keeps its joined messages | core unit | kept prefix holds them |
| Workers and subagents unchanged | existing tests | unchanged |
| `session.steer` joins a running turn; refuses an idle session (no turn starts) and an ended one | daemon | result / error, no session bound |
| A delegated task takes the message first | daemon | `joined_task`, inbox empty |
| `MessageJoined` reaches only opted-in attachments | daemon | owner sees it / plain attachment does not |
| A daemon killed after a join replays it | store | record replay holds it |
| Wire spelling | protocol fixtures | golden frames |
| Enter steers; strip shows steering, then clears | TUI app | states / a refusal keeps it queued with `↑ edit` |
| A joined message renders in place, as reopened | TUI model | live == rebuilt |
| Turn end re-queues unjoined; failure returns to composer | TUI model | both paths |
| #741 tests | TUI | unchanged |

## Verification

Focused `cargo test`s per crate, clippy, the full gate, sabotage per behavior;
a pty drive on the stub model (the steered text inside the same turn's next
request, the transcript showing it between the tool call and the answer); a
live LM Studio check that steers a correction mid-turn and judges the result.

## Risks and rollback

Derailing (lands only at a tool boundary; Esc Esc still interrupts); the
joined event racing the steer reply (client-chosen id); compaction may cut at a
joined message (a valid boundary); provider formats (user after tool results
is already sent by workers on every adapter). Rollback: revert; everything is
opt-in.

## Delivery

S1: core, protocol, client, daemon with tests. S2: TUI, docs, pty drive, live
check.

## Progress log

- 2026-12-15 — Plan agreed by the user with the worker kept first. S1 started
  on `feat/turn-steering-core` from `origin/dev` `441b0a36`.
- 2026-12-15 — S1 built. Refinements inside the plan: the result is
  `{joined: turn|task, joined_task?}`, since a control word a task takes names
  no task yet must never be re-sent as a turn; a steer carries user messages
  only (an assistant or tool message mid-loop breaks provider order) and is
  refused `InvalidRequest` otherwise; the wire rows and CHANGELOG for the
  method ship with S1, the TUI docs with S2. Evidence: core, daemon, store,
  client, and fixture tests; 13 sabotages caught; a raw-protocol drive of a
  scratch kotelid on a stub model showed the steered text in the same turn's
  next request after the tool result, answered in that turn, and the drive
  caught the start path's inbox wiring removed, which no unit test covers.
- 2026-12-15 — S2 built on `feat/tui-enter-steers`, stacked on S1. Enter on a
  running turn prepares the message as a turn's and sends it with
  `session.steer`; the strip shows `↳ steering` until `message_joined`, then the
  message renders in place as a reopened session renders it and joins both
  retries. Refusals, older daemons, compaction, and a turn ending unread fall
  back to #741's queue; `↑` takes back only a waiting message. Found live: a
  message naming no file while a coordinated task and its step run joins no
  task, so it reaches the turn only once the task ends; documented in the
  routing page rather than changed, as injection's rules are I-063's. Evidence:
  12 TUI tests, 17 sabotages caught, a pty drive on a stub model, LM Studio
  `qwen/qwen4-35b-a3b` PASS (a mid-turn correction answered in the same turn:
  total 335), worker-first through the TUI on the delegation stub, and the
  full gate.
