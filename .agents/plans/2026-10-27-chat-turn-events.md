# Chat turns on the event bus

Status: complete — 2026-10-27

## Goal

Every client sees what a session's chat agent is doing. The daemon publishes
when a chat turn starts and ends, so the session root card (ADR-0012) shows
the real turn state in the web, the GUI, and any TUI, not only in the client
that runs the chat. A session is known from its first turn rather than from
its first delegated task.

## Today (checked in code)

- No chat-turn event exists. `ChatEvent` streams only to clients attached to
  the chat session. `ChatService` holds no `EventService`
  (`crates/application/src/daemon/chat.rs`).
- Root state is guessed in three places: `root_state` in
  `apps/tui/src/view/tasks/graph.rs`, `root_face` in
  `apps/gui/src/graph_view.rs`, and `sessions(tasks)` in
  `apps/kotelid/web/graph.js`. Each shows "turn running" only for a chat that
  client runs itself (the web never does). Otherwise it shows "working" while
  a task is open and "idle" when none is.
- Sessions come only from `TaskSummary.session` (`AgentGraph::set_tasks`,
  `sessions(tasks)`), so a chat that has not delegated yet has no root.
- Every agent turn ends through `ChatSession::finish`, which wins exactly
  once: on completion, on failure, and from `interrupt`, which aborts the
  turn's task before it can clean up
  (`crates/application/src/daemon/chat/session.rs`).
- TUI, GUI, and web subscribe with `SubscribeFilter::all()` and replay from
  cursor 0. `koteli-cli trace` and `log` filter by task, so events with no
  task id never reach them.

## Scope

- In: two `Event` variants and their outcome enum; publishing them from
  daemon agent turns; the root card's state and the session lists in
  `koteli-graph`, the TUI, the GUI, and the web; CLI event lines; docs.
- Out: plain completions (`chat.session.start`), which are not agent turns;
  the prompt text and the turn's title (events carry ids only, so subscribers
  see no chat content); a "waiting for approval" turn event (the GUI keeps
  its local one); steering the root from the web (chat RPCs stay TCP-only).

## Changes

| File | Change and why |
|---|---|
| `crates/shared/src/event.rs` | `ChatTurnStarted { session, turn_id }` and `ChatTurnEnded { session, turn_id, outcome }`, with `ChatTurnOutcome` = `completed`, `failed`, or `interrupted` (snake_case). `session` is the conversation id (`TaskSummary.session`) and `turn_id` is the chat session id. Neither has a task or agent id, so task and agent filters skip them. `format_readable` arms and a serde shape test. |
| `crates/application/src/daemon/chat/session.rs` | An optional turn announcer on `ChatSession`. The `finish` call that wins publishes `ChatTurnEnded` exactly once. `interrupt` reports `interrupted`. |
| `crates/application/src/daemon/chat.rs` | `ChatService::new` takes the `EventService`. `start_agent_turn` publishes `ChatTurnStarted` after binding the conversation and gives the session its announcer. |
| `crates/application/src/daemon/events.rs` | A `publish` on `EventService` (it has none yet), with no agent id. |
| `crates/application/src/daemon/bootstrap.rs` | Pass `events` to `ChatService::new`. |
| `crates/graph/src/lib.rs` | `AgentGraph::apply` tracks each session's turn: running, or the last outcome. `SessionRoot` gains `turn_running` and `last_turn`. `set_tasks` keeps sessions known only from turns, titled "Chat session" until a task names them. One `root_state` rule: "turn running" while a turn runs, else "working" while a task is open, else "turn failed" or "interrupted" after such a turn, else "idle". |
| `apps/tui/src/view/tasks/graph.rs` | `root_state` uses the shared rule. The local busy flag stays as a fallback for the moment before the event arrives. |
| `apps/gui/src/graph_view.rs` | `root_face` uses the shared rule and keeps its local "needs approval". |
| `apps/kotelid/web/graph.js`, `graph.test.js`, `index.html` | The web model applies the two events into `graph.turns`. `sessions(tasks, turns)` merges turn-only sessions and gives each root the same state rule. The sidebar and root card show it. |
| `apps/cli/src/output/events.rs` | Lines `session <short>: turn started` and `session <short>: turn <outcome>`. |
| `apps/tui/src/daemon/events.rs`, `apps/gui/src/model.rs` | Only if their matches need the new arms. |
| `docs/operations/node-graph.md`, `dev/gaps.md`, `CHANGELOG.md` | The events and the root state. The gaps row "Chat agent as the root card" drops "no chat-turn event exists". |

## Behavior and compatibility

- New wire values: two additive `Event` variants on TCP subscriptions and
  SSE, same shape as earlier `AgentNode*` additions (#35). No persisted
  format: the journal is in memory.
- Version skew: a client older than this daemon that subscribes to all
  events fails to decode the new variant (`UnexpectedFrame`) and reconnects.
  #35's variants had the same effect. Clients and daemon ship together, so
  the CHANGELOG notes "upgrade clients with the daemon" and nothing more.
- Visible change: web and GUI root cards say "turn running" during any
  session's turn. The web sidebar and the session lists show a chat once it
  has taken a turn, not only once it has delegated.

## Tests

- Daemon (`chat.rs`, mock provider): a turn publishes `ChatTurnStarted`
  then one `ChatTurnEnded { completed }` with the same `turn_id` and
  `session`. An interrupted turn publishes exactly one `interrupted`, never
  a second `failed`. A plain completion publishes neither.
- `session.rs`: a second `finish` after an interrupt publishes nothing.
- `koteli-graph`: the root state follows started → running, ended failed →
  "turn failed", an open task wins over a past outcome, and a turn-only
  session is listed and titled "Chat session". Replaying the same events
  twice gives the same state.
- `graph.test.js` mirrors the Rust cases, and malformed payloads are ignored.
- `shared`: the serde shape of both variants and the outcome spelling.
- CLI: the two event lines.

## Verification

`cargo test` for `koteli-shared`, `koteli-application` (chat), `koteli-graph`,
`koteli-cli`, `koteli` (TUI graph view), and `koteli-gui`, which is checked
locally because the gate excludes it. Then `bun test` and the full gate. Live
on a scratch-`HOME` daemon with the fake model (L8): run a turn from one TUI
and watch a second TUI's overview and the dashboard in headless Chromium
show "turn running", then "idle". Interrupt a turn and see "interrupted".

## Risks and rollback

- An event published while the turn holds a lock could stall the turn. To
  avoid that, publish outside the session's locks; the bus append is an
  in-memory push.
- Interrupt aborts the turn's task, so the end event must not live in that
  task. Publishing it from `finish` covers that path.
- Rollback: revert the PR. The variants are additive and nothing persists
  them.

## Approvals needed

None: no new dependency, no deletion or rename, no persisted schema, and no
migration guide (additive).

## Progress log

- 2026-10-27 — drafted on `feat/chat-turn-events` from master 4d86c4c.
  Next: agreement.
- 2026-10-27 — agreed as drafted. Built. Changes from the draft: no CLI
  event lines. The CLI renders events only for `trace` and `log`, whose
  task filter never delivers turn events, so the lines would be dead code.
  The TUI keeps turn events out of its event log, as it does `AgentNode*`.
  The GUI pane of a chat that runs elsewhere names the root state. Verified:
  shared 5, application chat 56, koteli-graph 21, TUI graph view 9, GUI 41,
  bun 50, and the full gate (10 steps). Live, on a scratch-`HOME` daemon with
  a `mock` profile: `koteli-cli ask` produced `ChatTurnStarted` and then
  `ChatTurnEnded { completed }` with the same ids on `/api/events`. The
  dashboard in headless Chromium listed that never-delegating chat as
  `Chat session … 0 task(s) idle` and picked up a second `ask` without a
  reload, with no page errors. Not seen live: `turn running` and
  `interrupted`, because a mock turn ends at once (covered by the unit tests).
