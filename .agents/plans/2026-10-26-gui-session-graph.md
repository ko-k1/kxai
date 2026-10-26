# GUI session graph

Status: complete — 2026-10-27 (G1–G3; Windows still to be run by the user)

## Goal

`koteli-gui` gets the session graph that the TUI and the web dashboard have
(ADR-0012: the graph is a session's orchestration, seen and controlled per
session), closing the `dev/gaps.md` rows "gpui graph view in koteli-gui",
and for the GUI "Expandable detail panels" and "Live arrow-key navigation".

## Today (checked in code)

- The TUI's agent graph lives in `apps/tui/src/model/graph.rs` (856 lines)
  and `graph/canvas.rs` (540). Their pure parts are the node store (nodes,
  bounds, session roots from `set_tasks`, `visible_ids`, `card_parent`,
  settling by task end) and the tree placement in `arrange` (depth, row,
  edges). The TUI-only parts are per-view canvases in cells, the pane,
  and ratatui `Rect` areas. `apps/tui/src/daemon/events.rs` maps each
  `AgentNode*` and task-end event onto the store.
- The store depends only on `koteli-protocol`, `koteli-shared`, and `uuid`.
- The GUI (`apps/gui`) has chat threads (thread id = conversation id = the
  session of the tasks it delegates), a task list and detail, and one
  all-events subscription; `model.rs` must stay free of GPUI, client,
  tokio, fs, and env. gpui 0.2.2 has absolute positioning, `canvas` +
  `paint_path` for wires, and drag, move, and wheel handlers.
- The web graph is JavaScript (`apps/kotelid/web/graph.js`) and cannot share
  Rust code; its rules are what the TUI model already mirrors.

## Stages

Each stage is its own pull request, like S1–S3.

### G1 — one graph model for the Rust clients (refactor, no behavior change)

- New pure crate `crates/graph` (`koteli-graph`; depends on
  `koteli-shared`, `koteli-protocol`, `uuid`): `GraphScope`, `SessionRoot`,
  `GraphNode` and its entry types, the node store `AgentGraph` (moved from
  the TUI's `GraphData`), `AgentGraph::apply(&Event)` (moved from the TUI's
  event mapping), and `tree_slots(scope)` (depth, row, and edges, moved out
  of `arrange`).
- The TUI keeps selection, canvases, pane, and areas in `GraphData`, which
  holds an `AgentGraph`; `arrange` maps slots to cells. The store's tests
  move with it.
- `scripts/check_dependency_boundaries.py`: `koteli-graph` must not depend
  on client, tokio, GPUI, ratatui, or I/O. The matching row in
  `.agents/rules/architecture.md` is proposed through improve-agents, not
  edited.
- Docs: `docs/architecture/project-structure.md`, `docs/generated/`
  (regenerated), `.agents/reference/workspace.md`, `docs/operations/node-graph.md`
  (where the model lives), `dev/gaps.md` ("AgentNodeStore": one Rust model,
  still per client).

### G2 — the GUI graph, viewing

- `Nav::Graph(GraphScope)`; the model holds an `AgentGraph` fed by
  `EventReceived` and the task list, and per-view canvas state in pixels
  (offset, moved cards). The GUI subscribes from cursor 0 so the graph
  rebuilds from the daemon's retained history, as the web does.
- Entry points: a graph button per chat thread (its session graph) and an
  `Overview` in the sidebar; a task's detail opens its task graph.
- The view: cards (title, tag, state, newest step, step and tool counts)
  placed from `tree_slots`, wires painted on a `canvas` coloured by the
  child's state, drag a card to move it, drag empty canvas or the wheel to
  pan, `Re-layout`. A click opens a read-only agent pane: the node's
  timeline. A root card of a thread this GUI runs shows the turn's state
  and offers Stop (the thread's existing stop).
- Tests: reducer tests (events build nodes, navigation, drag and pan state)
  and pixel layout tests; live on Linux against a scratch daemon on the fake
  model, with a screenshot.

### G3 — the GUI graph, controlling

- The pane steers a running worker (`agent.steer`: ask, interrupt, take
  control, release, approve, deny), as the TUI and web panes do; `needs you`
  on cards that wait.
- Keyboard: Tab between cards, Enter opens the pane, arrow keys move the
  selected card, Escape closes the pane; collapse a card.

## Not in scope

A daemon-side shared graph store or graph API (the web keeps its own JS
model); zoom in the GUI (pan only) unless G2 shows it is needed.

## Compatibility

G1 is internal. G2 and G3 add GUI behavior only; no wire or persisted
format changes.

## Progress log

- 2026-10-26 — drafted on `feat/gui-session-graph`. Next: agreement.
- 2026-10-26 — agreed: three PRs, G1 first. G1 built: `koteli-graph` holds the store, `apply`, and `tree_slots`; the TUI wraps it (`Deref`) and clears its selection when the store drops a node. Verified: TUI 630 tests before, 622 after with 9 moved out and 1 added; `koteli-graph` 11; gate passed. Next: G2.
- 2026-10-27 — G2 built on `feat/gui-graph-view`: `Nav::Graph`, the pixel canvas (`apps/gui/src/graph.rs`), the view and read-only pane, the subscription from cursor 0 with a one-time resume past a history gap, coalesced task refreshes, and UUID thread ids (a session graph is named by UUID). Live on Linux in a headless sway with the GUI on its Xwayland (xdotool for input, grim for screenshots): the overview rebuilt a CLI session's three agents from history; a card click opened its timeline; card drag, canvas drag, wheel pan, and Re-layout worked; a thread's session graph and root pane worked; the live check found and fixed a squashed card row. Not live-checked: a running GUI turn's root card and Stop, because the scratch daemon answers GUI turns with the mock provider (reducer-tested instead). Next: G3.
- 2026-10-27 — G3 built on `feat/gui-graph-steer`: the pane steers workers (`Effect::SteerAgent` → `DaemonGateway::steer_agent`), checked against `steer_actions` and the waiting approval, with a sent-mode note; a selection separate from the pane; `Tab`/`Shift+Tab`/`Enter`/`Escape`/arrows/`Z` in an `AgentCanvas` key context and `Alt+I/C/R/A/D` in `AgentGraph`; collapse through a corner toggle hit-tested in `graph.rs`. Live on Linux (headless sway, fake model at 12 s per call): keys selected, opened, and interrupted a worker; Take control by button and `Alt+C` reached `controlled`/`awaiting`; Approve ran the waiting call; Ask showed as `You`; a refused steer showed the daemon's `not running`; collapse, arrow moves, and `Z` worked. Found and fixed live: `Enter` now pans the card beside the pane, and a click on a pane button gives the keys back to the canvas. Not live: a successful `Release` (the fake task ended first; reducer-tested). Found, out of scope: in `koteli-graph` a step that arrives after a node's task ended flips it from failed back to thinking, so panes offer steering to a gone worker.
