# Web dashboard agent graph (Roadmap 2.3)

Status: complete — 2026-10-22

## Goal

The kotelid dashboard draws the agent node graph as SVG: one node per
`AgentNodeSpawned`, edges from `parent_id`, colored by state, updated live
from the SSE stream. Clicking a node opens a details panel with its thinking
steps, tool calls, and output. This ticks roadmap 2.3 and makes the web half
of `docs/operations/node-graph.md` Current.

## Scope

- In: `apps/kotelid/web/` (dashboard), one static route in
  `apps/kotelid/src/http.rs`, the node-graph doc, roadmap, gaps ledger,
  changelog.
- Out: the GPUI graph; a canonical server-side graph (roadmap 2.2's open
  item: each client still accumulates its own); new event types such as
  `AgentNodeStateChanged`, so there is no failed or waiting node state;
  canvas rendering, zoom, and pan; CI changes.

## Design

- **Model (`web/graph.js`, pure, no DOM).** `createGraph()`, then
  `applyEvent(graph, eventName, payload)` folds the four `AgentNode*` events
  the way the TUI's `GraphData` does: first spawn wins, unknown ids are
  ignored, states `thinking` → `tool` → `done`, at most 256 nodes (the oldest
  goes first), and 100 thinking steps and 100 tool calls per node.
  `layout(graph, taskId | null)` returns positions for a top-down tree:
  roots in spawn order, children under their parent, and an orphan whose
  parent was evicted or is in another task drawn as a root. It is a
  deterministic tidy-tree layout that needs no library.
- **View (`index.html`).** The task detail panel gets `Events | Graph` tabs.
  Graph shows that task's nodes; a sidebar toolbar button `Agents` shows
  every node. The SVG uses `role="img"` with a text summary; each node is a
  focusable `<g>` (Tab, then Enter or click) that opens the details panel
  beside the graph. All text goes through `textContent`/`escHtml`. Redraws
  are coalesced to one per animation frame.
- **Backfill.** Without a cursor the SSE stream starts at the live head, so
  a dashboard opened after a task ran shows nothing. The dashboard now
  connects with `cursor=0`. When the journal has dropped those events, the
  gap frame names `oldest_available_cursor`, and the first connect reconnects
  from there, not from `next_cursor`. Later gaps keep today's behavior. The
  journal keeps 4096 events. Replaying them would call `refreshTasks()` once
  per task event, so that call is debounced (one fetch per 200 ms burst).
  The event log of a selected task also fills from history, where today it
  says "Listening for live events".
- **Serving.** `GET /graph.js` returns `include_str!("../web/graph.js")` as
  `text/javascript`, behind the same session and origin layers as `/`. The
  OpenAPI route-equality test learns that `/graph.js`, like `/`, is a page
  asset and not an API route.

## Changes

| File | Change and why |
|---|---|
| `apps/kotelid/web/graph.js` (new) | Graph model and layout, pure functions, also loadable by `bun test` |
| `apps/kotelid/web/graph.test.js` (new) | `bun test` for the model and layout |
| `apps/kotelid/web/index.html` | Tabs, `Agents` view, SVG renderer, details panel, `cursor=0` backfill, debounced `refreshTasks` |
| `apps/kotelid/src/http.rs` | `/graph.js` route, its test, and the OpenAPI test's asset exclusion |
| `docs/operations/node-graph.md` | Web Dashboard section becomes Current, with its bounds |
| `docs/vision/roadmap.md`, `dev/gaps.md`, `CHANGELOG.md` | Tick 2.3, record the change |

## Behavior and compatibility

- The dashboard shows a graph tab and replays retained history on load. No
  wire, persisted, config, or CLI change. `/api/events?cursor=0` already
  exists. The new `/graph.js` route is not an API route, so it stays out of
  OpenAPI.

## Tests

- Success (bun): spawn, think, tool, and output events produce one node
  with that state sequence and history; a child lays out below its parent;
  a task filter hides other tasks' nodes; replaying the same spawn twice
  keeps one node.
- Failure and bounds (bun): events for an unknown id are ignored; the 257th
  node evicts the first and its child becomes a root; the 101st step drops
  the oldest; a malformed payload is ignored without throwing.
- Rust: `GET /graph.js` with a session returns `text/javascript` and the file
  body; without one it is refused like `/`; the OpenAPI test still passes.

## Verification

`cargo test -p kotelid`, `bun test apps/kotelid/web/`, and the full gate.
Manual check: a test daemon on spare ports (SIGTERM afterwards, L1) with the
mock provider and a multi-file task, so a coordinator spawns children. Load
the dashboard login link with headless Chromium
(`nix run nixpkgs#chromium -- --headless --screenshot`) or a fetch-based
check, and confirm the graph renders nodes and edges and that a reload
backfills them.

## Risks and rollback

- Replaying 4096 events on load could make first paint slow. The redraw and
  `refreshTasks` are coalesced; measure load time against the manual
  daemon.
- CI has no JS runtime, so the bun tests run locally only. Adding bun to
  the gate is a separate proposal through improve-agents.
- Rollback: revert the commit; nothing persisted.

## Approvals needed

None: no new production dependency, deletion, rename, persisted schema, or
migration. The new files are a static asset and its test.

## Progress log

- 2026-10-22 — plan drafted on `feat/web-graph`. Next: agreement.
- 2026-10-22 — agreed as drafted. Implemented; deviations found while
  building, each checked against a live daemon:
  - `/graph.js` is documented in OpenAPI beside `/`, which the spec already
    lists, rather than exempted from the route-equality test.
  - A coordinator's children run as their own tasks, so a task's graph
    includes the descendants of its nodes; the TUI filters by task only.
  - The coordinator never gets `AgentNodeOutput`, and a worker's output
    precedes its task's failure, so `TaskCompleted`/`TaskFailed` settle a
    task's nodes as done or failed (a `failed` state the TUI lacks).
  - Node labels are all the task kind, so a node shows its task's
    description, cut from the middle.
  - Reconnects are manual, from the cursor after the last delivered event:
    a `cursor` query outranks `Last-Event-ID`, so the browser's reconnect
    would replay from 0 again. The gap arrives inside a 200 stream, so the
    backfill flag clears on the first event, not on open.
  - The selected task's event log does not fill from history: replay ends
    before a task is clicked.
  Verification: `bun test apps/kotelid/web/` 16 pass; `cargo test -p
  kotelid --lib http::` 10 pass; headless Chromium over CDP against a test
  daemon: a page opened after the task backfilled 3 nodes and 2 edges, a
  page opened first went from 0 to 3 nodes live, node details and focus
  worked, no console errors. Gate (`--exclude-gui`): passed, 10 steps.
