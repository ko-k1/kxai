# Agent canvas: draggable node graph with a steerable agent pane

Status: complete — 2026-10-22

## Goal

The web dashboard and the TUI show agents as cards on a canvas you can pan,
zoom (web), and rearrange by dragging, in the style of
`node-graph-example.jpg`. Clicking a card opens a pane on the right with
that agent's working conversation, where you can ask it something, interrupt
it, or take control of it. Builds on the web graph (#33).

Decided with the user (2026-10-22): node controls are the agent pane (ask,
interrupt, take control); the TUI gets a canvas with mouse drag; dragged
positions are kept per client for the session; the work lands as new PRs on
top of #33.

## Today (checked in code)

- A worker's mailbox drops every message except `Shutdown`
  (`crates/agents/src/worker/events.rs:49-61`); `RuntimeHandle::send_to_agent`
  exists but nothing calls it.
- Cancel stops a worker at the next turn boundary; `Suspended` exists in the
  state machines but nothing enters it. The task deadline drops the future
  (`crates/core/src/runtime/dispatch.rs:83-94`).
- The worker's conversation is a local in `execute` and is never published:
  events carry reasoning *or* content per turn, finished tool calls, and
  reasoning tokens, not the task prompt or the message structure.
- Worker tools always execute (`before_tool_call` returns `Execute`); only
  chat turns have confirmation prompts.
- The TUI captures the mouse and already drags in chat selection; its graph
  mode is a list.

## Phases (one PR each, in order)

### G1 — Web canvas (dashboard only, no daemon change)

- Canvas: dotted grid; drag empty space to pan, wheel to zoom (0.25–2×),
  `Fit` button; SVG wires under HTML cards.
- Card: header with collapse chevron, title (task description), a tag with
  the task kind, and a state pill; body with the newest thinking step, tool
  call count, and output preview; collapsed cards show the header only.
- Ports: a `parent` port on the left of each card and a `spawn` port on the
  right; a wire runs from a parent's `spawn` port to the child's `parent`
  port, coloured by the child's state.
- Drag cards by the header (pointer events, works with touch); positions
  start from the tree layout and are kept in `sessionStorage` per
  dashboard tab; new nodes are placed by the layout without moving dragged
  ones; `Re-layout` resets.
- Selected card: a floating toolbar — center, collapse, cancel task,
  retry task.
- Clicking a card opens the agent pane on the right: G1 shows what events
  already carry (thinking steps, tool calls, output) as a conversation;
  the composer and control buttons appear in G2.
- Keyboard: Tab between cards, Enter opens the pane, arrow keys move the
  selected card, `+`/`-` zoom.

### G2 — Agent conversation and steering (daemon, protocol, web)

- **Conversation events** (new `Event` variants, additive):
  `AgentNodeMessage { id, task_id, role, content }` with role `task` (the
  worker's prompt), `assistant` (each turn's content; reasoning stays in
  `AgentNodeThinking`), and `human` (a steering message);
  `AgentNodeControl { id, task_id, mode }` with mode `running`,
  `interrupting`, `paused`, `controlled`; and
  `AgentNodeApproval { id, task_id, call_id, tool, args }` for a tool call
  waiting for a human.
- **Steering** — one RPC `agent.steer { agent_id, action }`, also
  `POST /api/agents/{id}/steer`, delivered through `send_to_agent` as a new
  mailbox message:
  - `ask { text }`: appended as a user message before the agent's next
    model turn; it does not pause the agent.
  - `interrupt`: the agent stops at the next boundary (after the current
    model call or tool) and waits; an `ask` resumes it with that message,
    `release` resumes it as it was.
  - `take_control`: step mode. After every model turn the agent waits for
    the human's next message, and every tool call waits for
    `approve { call_id }` or `deny { call_id, reason }`. `release` returns
    it to running on its own.
- **Waiting and the deadline**: time spent waiting for a human does not
  count against the task deadline; a wait longer than 30 minutes ends like
  a cancel. If the runtime cannot pause the deadline cleanly, the fallback
  is extending it by the time waited; checked first in G2.
- Errors: unknown agent, agent not running (finished, failed, cancelled),
  and an action invalid in the current mode (approve with no pending call).
- Web pane: composer (`ask`), Interrupt / Take control / Release buttons,
  approval cards with Approve / Deny, mode shown on the card.

### G3 — TUI canvas and agent pane

- Graph mode becomes a canvas of box-drawn cards (title, kind, state) with
  wires drawn in line characters (orthogonal elbows); positions start from
  the shared tree layout rules.
- Mouse: drag a card's border or title to move it, drag empty space to
  pan, click to select; keys: arrows select, `H/J/K/L` move the selected
  card, `hjkl` pan, `0` re-layout.
- Enter or a click opens the agent pane on the right: the conversation,
  a one-line composer (`ask`), `i` interrupt, `t` take control, `r`
  release, `a`/`d` approve or deny a pending tool call, `c` cancel task.
- Positions live in TUI memory for the session.

## Behavior and compatibility

- G1: dashboard only.
- G2: new `Event` variants, a new mailbox `Message` variant, a new RPC and
  HTTP route; all additive. Protocol fixtures for the new method and events;
  OpenAPI documents the route. How a client older than G2 handles an
  unknown event variant is checked in G2; daemon and clients ship together
  from this workspace, as with T-046's chat event variants. No persisted
  format.
- G3: TUI only; no `tui.toml` keys unless the key bindings must be
  configurable (then they follow the existing key table rules).

## Tests

- G1 (bun): layout seeds positions; dragged positions survive new nodes and
  re-render; collapse and zoom bounds; wire endpoints follow moved cards.
  CDP: drag a card in Chromium and check its position after a live update
  and a reload of the tab.
- G2 (Rust): `ask` reaches the next model turn's request; `interrupt`
  waits and `ask` resumes; `take_control` gates each tool call and denies
  on `deny`; steering a finished agent is refused; a paused agent does not
  hit the deadline; cancel while paused stops it; protocol round-trips for
  the new method and events; HTTP route and OpenAPI test.
- G3 (Rust): card placement and wire routing on a test buffer; drag moves
  a card and pans the view; the pane sends `ask` and the control keys.

## Verification

Per phase: focused `cargo test -p` for touched packages, `bun test
apps/kotelid/web/`, the full gate; a live check against a test daemon with
the mock provider (web through headless Chromium over CDP, TUI through
tmux), stopped with SIGTERM.

## Risks and rollback

- G2 changes the worker loop every task uses; a bug there stalls tasks. The
  steering path is idle unless a message arrives, and every wait has a
  bound.
- The mock provider finishes a worker in milliseconds, so live steering
  checks need a slow test backend (a test-only delay), never a `Mock*` type
  in production code.
- Each phase reverts on its own; nothing persisted.

## Approvals needed

- G2's new wire surfaces (events, RPC, HTTP route) are additive, so no
  migration guide; listed here for agreement.
- No new production dependencies, deletions, renames, or persisted schemas.

## Progress log

- 2026-10-22 — plan drafted on `feat/agent-canvas` (stacked on
  `feat/web-graph`, #33). Next: agreement.
- 2026-10-22 — agreed as drafted. G1 built. Changes from the draft: the
  pane has no composer until G2; dragging a card selects it and raises it,
  because a new card can take its tree slot under a placed card; card titles
  are cut from the middle to the measured header width. Verified: `bun
  test` 24 pass; headless Chromium over CDP with real mouse and key input
  against a test daemon: drag (200, 120 px), placed card unmoved by a live
  task, pan, wheel zoom, select, toolbar collapse, arrow key (16 px), reload
  restores position and collapse, re-layout, no title clipped, no console
  errors. Next: G2.
- 2026-10-22 — G1 opened as #34. G2 built on `feat/agent-steering`.
  Changes from the draft: take control waits before every tool call and
  after every answer, not before every model turn as well (each tool call
  already needs a decision); a decision that reaches the mailbox before its
  call reaches the gate is kept (bounded at 32) instead of dropped; an ask
  sent while the worker writes its answer continues the work; the deadline
  is paused, not extended, through a wait clock on the mailbox; `release`
  during an approval runs the call. The pane says a control was sent until
  the worker's mode changes, because a worker reads steering only between
  steps. Verified: core 60, agents 73, kotelid 39, shared 33, protocol 26,
  bun 32 tests; live against a daemon on a slow fake OpenAI-compatible
  model (no production test code), through headless Chromium with real
  clicks and typing: take control over HTTP, approve, ask after an answer,
  release; then interrupt, take control while paused, ask, deny with a
  reason that reached the model, release; no console errors. Next: G3.
- 2026-10-22 — G2 opened as #35. G3 built on `feat/tui-agent-canvas`.
  Changes from the draft: `hjkl` pan conflicted with `j`/`k` selection, so
  `j`/`k` select, `h`/`l`/←/→ and PgUp/PgDn pan, and `H`/`J`/`K`/`L` move
  the card; steering keys are Alt-based (Alt+i/c/r/a/d) so plain letters
  type into the composer, which Tab focuses; `c` stays cancel task. The
  pane wraps text with the transcript's width-profile wrapping; counts sit
  on the card's bottom border. The TUI still shows only agents it saw live
  (no history replay). Verified: koteli 626 tests (model, canvas geometry,
  renderer on TestBackend buffers, mouse and key input); live in tmux
  against the fake-model daemon: a real SGR mouse drag moved a card, take
  control → approve → answer → ask → reply → release → settled, and
  interrupt → paused → ask → resumed, with the sent note shown at once.
  Complete.
