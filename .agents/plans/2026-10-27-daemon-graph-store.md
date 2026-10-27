# The daemon keeps the agent graph

Status: complete — 2026-10-27

## Goal

The daemon owns one agent graph, folded from its own event bus for its whole
life, and serves it as a snapshot. Clients (TUI, GUI, web) start from that
snapshot and apply only live events after it, so every client shows the same
graph on connect and an agent stays in the graph after the event journal has
dropped its early events. This closes Phase 2's last open roadmap box,
"canonical cross-client graph state".

## Today (checked in code)

- No daemon-side graph: `docs/operations/node-graph.md` ("Each consumer
  builds its own graph model … No `AgentNodeStore`") and `dev/gaps.md`
  (AgentNodeStore 🟡 Partial).
- Each client subscribes from cursor 0 and folds the retained journal:
  TUI `apps/tui/src/daemon/service.rs`, GUI `apps/gui/src/gateway.rs`
  (`subscribe_events_from(.., Some(0))`), web `apps/kotelid/web/index.html`
  (`connectSSE(0)`). On a gap each resumes once at the oldest kept event.
- The journal keeps 4096 events (`DEFAULT_JOURNAL_RETENTION`,
  `crates/core/src/event.rs`). Every thinking step, tool call, message, and
  model call is an event, so a few busy workers roll it over: older agents'
  `AgentNodeSpawned` is gone and their later steps are dropped as unknown.
  Clients that connect at different times then draw different graphs.
- Two folds of the same rules: `koteli-graph` (Rust, TUI and GUI) and
  `apps/kotelid/web/graph.js`; `fix/graph-settled-nodes` had to fix both.
- `koteli-graph` may depend only on shared and protocol, and
  `koteli-application` does not use it (`scripts/check_dependency_boundaries.py`).
- A full graph can exceed a frame: 256 nodes × 300 timeline entries of up to
  16 KiB, against `MAX_FRAME_BYTES` = 16 MiB.

## Scope

- In: `koteli-graph`, `koteli-protocol`, `koteli-application` (daemon),
  `kotelid` (TCP, HTTP, OpenAPI, web), `koteli-client`, the TUI and GUI
  daemon gateways and graph seeding, the boundary script, docs.
- Out: the web keeping its JS fold for live events (removing it needs the
  daemon to push card updates; a later decision); persistence across daemon
  restarts (the graph lives in daemon memory like the task journal);
  aggregate metrics; changes to which events exist.

## Phases (one PR each, in order)

### D1 — The daemon graph and its read API (additive)

| File | Change and why |
|---|---|
| `crates/protocol/src/graph.rs` (new), `lib.rs` | Wire types: `GraphSnapshot { cursor, complete, sessions, nodes }` with card-level `GraphCard` (id, label, parent, task, session, state, control, steerable, metrics, latest line, pending approval) and `GraphNodeDetail { card, timeline }`; serde fixtures pin names and enum spellings |
| `crates/protocol/src/method.rs` | `RpcMethod::GraphSnapshot` (`graph.snapshot`) and `RpcMethod::GraphNode` (`graph.node`, by node id) |
| `crates/graph/src/lib.rs`, `snapshot.rs` (new) | `AgentGraph::snapshot()`, `node_detail(id)`, and `from_snapshot()`; a per-node timeline byte budget (256 KiB, oldest entries dropped) so a long-lived daemon stays bounded (worst case 64 MiB, the journal's own worst case) |
| `crates/application/src/daemon/graph.rs` (new), `application.rs`, `bootstrap.rs` | `GraphService`: subscribes to all events from cursor 0 at daemon start, folds each into an `AgentGraph` behind a lock with the last applied cursor, refreshes task sessions from `TaskService` on task lifecycle events, and answers snapshot/detail. A journal gap sets `complete: false` instead of failing |
| `apps/kotelid/src/handler/…` (TCP dispatch), `http.rs`, `web/openapi.json` | TCP methods; `GET /api/graph` and `GET /api/graph/nodes/{id}` (same auth and origin guard as `/api/tasks`) |
| `crates/client/src/client.rs` | `graph_snapshot()` and `graph_node(id)`, added so existing implementors keep compiling |
| `crates/application/Cargo.toml`, `scripts/check_dependency_boundaries.py`, `docs/generated/crate-dependencies.md` | allow `koteli-application → koteli-graph`; the WHY says the graph is now daemon state that clients mirror |
| `docs/operations/node-graph.md`, `docs/core/event-system.md` if it names consumers, `dev/gaps.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` | describe the store and API; roadmap table row for Phase 2 (it still says "TUI only") |

### D2 — TUI and GUI start from the snapshot

| File | Change and why |
|---|---|
| `apps/tui/src/daemon/service.rs`, `connect.rs`, `model/graph.rs`, `update/graph.rs` | on connect: `graph.snapshot` → `AgentGraph::from_snapshot`, subscribe from `cursor + 1`; opening a pane fetches `graph.node` and live entries append after it. A daemon without the method (`method_not_found`) falls back to today's cursor-0 replay |
| `apps/gui/src/gateway.rs`, `graph_view.rs`, `model.rs` | the same, keeping `model.rs` free of client/tokio |

### D3 — The web starts from the snapshot

| File | Change and why |
|---|---|
| `apps/kotelid/web/graph.js`, `graph.test.js`, `index.html` | load `/api/graph`, build the JS graph from it, open SSE at `cursor + 1`; the pane loads `/api/graph/nodes/{id}`; the JS fold stays for live events |

## Behavior and compatibility

- Additive only: two RPC methods, two GET routes, new wire types, a client
  method. Older clients keep replaying from cursor 0 and still work; newer
  clients fall back against an older daemon.
- Visible change: an agent whose spawn left the journal still appears, and
  a TUI, GUI, and dashboard opened at different times show the same cards.
- A node's pane holds at most 256 KiB of timeline text in every client (new
  bound; today only the entry count is bounded).
- No persisted format changes; no migration guide.

## Tests

- Success: `koteli-graph` snapshot round-trip (`from_snapshot(snapshot())`
  gives the same cards, sessions, and tree slots); `GraphService` folds a
  scripted event sequence and its snapshot equals a client fold of the same
  events; a node survives journal rollover (publish > retention events after
  its spawn, the snapshot still has it, cursor-0 replay would not); TCP and
  HTTP return the snapshot and a node detail; protocol fixtures for both
  methods; TUI/GUI reducers seed from a snapshot and apply only later
  cursors; web `bun test` for `fromSnapshot`.
- Failure: `graph.node` for an unknown id is not-found on TCP and 404 on
  HTTP; a journal gap marks the snapshot incomplete; an old daemon
  (`method_not_found`) makes TUI and GUI fall back to cursor-0 replay; the
  timeline byte budget drops oldest entries.

## Verification

Per phase: `cargo test -p koteli-graph -p koteli-protocol -p
koteli-application`, `-p kotelid`, `-p koteli -p koteli-gui` as touched,
`bun test`, `scripts/check_dependency_boundaries.py`, then the full gate.
Live (scratch `HOME`, fake tool-calling model): delegate enough work to roll
the journal over, then open the TUI in tmux, the GUI in headless sway, and
the dashboard in headless Chromium, and check all three show the same cards,
including the agents whose spawn left the journal.

## Risks and rollback

- Snapshot/subscription race: the snapshot carries the cursor it reflects
  and the client subscribes from the next one, so nothing is missed or
  applied twice. Tested.
- The daemon's fold is a second subscriber on the bus; it uses the same lag
  recovery as other subscribers and degrades to `complete: false`.
- Daemon memory grows by the bounded graph. Rollback: each phase is one PR;
  reverting D2/D3 restores cursor-0 replay, reverting D1 removes the API.

## Approvals needed

- New internal edge `koteli-application → koteli-graph` (boundary map
  change). No new crates.io dependencies.
- New public RPC methods, HTTP routes, and wire types (additive).
- No deletions, renames, persisted schemas, or migration guides.

## Progress log

- 2026-10-27 — drafted on `feat/daemon-graph-store` from origin/master
  c3781fd. Next: agreement.
- 2026-10-27 — agreed ("next implementation" after the draft). D1 built.
  Changes from the draft: `from_snapshot` moves to D2, since cards carry no
  timeline and a client rebuild needs a design there; the service reads the
  task list per request instead of refreshing on task events; a malformed
  node id is invalid input (400), an unknown one not found (404); the fold's
  subscription stays out of `subscriber_count`. Verified: protocol 3 new
  tests, `koteli-graph` 26, application daemon 92 (5 new), `kotelid` 43 (2
  new), GUI check, full gate (10 steps). Live, on a scratch-`HOME` daemon
  with a `mock` profile: `/api/graph` empty at `next_cursor` 0; after one
  `koteli-cli ask` turn, `next_cursor` 2 and the session with `last_turn`
  `completed`; 404 and 400 as above; `subscriber_count` 0; SIGTERM removed
  `daemon.json`. Not seen live: agent cards and journal rollover, which need
  a delegating fake model (covered by the application tests). Next: D2.
- 2026-10-27 — D1 merged (#57). D2 built on `feat/graph-clients-snapshot`.
  Changes from the draft: a pane's history and the live events would race,
  so the client's event relay (the TUI service task, the GUI's
  `forward_events`) asks `graph.node` with a new `min_cursor` at the first
  event it has not relayed, the daemon waits up to 2 s for its fold to
  reach it, and the detail carries `next_cursor`; `load_detail` swaps the
  node in and `apply_at` skips its older events. Snapshot nodes seed their
  title, latest line, pending approval, and step and tool counts (cards
  gain `steps` and `tool_calls`) until their history loads. Verified:
  `koteli-graph` 29, protocol 40, application 172, `kotelid` 43, TUI 634
  (6 new), GUI 42 (1 new). Live, on a scratch-`HOME` daemon with a fake
  OpenAI-compatible model that delegates two notes: `/api/graph` had the
  root, coordinator, and two workers; the TUI in tmux drew them from the
  snapshot, a worker's pane loaded its whole history, and a second
  delegation arrived live. The live check found and fixed two things: cards
  said `0 steps` (counts now ride on the card) and a loaded node lost a
  step the timeline leaves out (the card's count and latest line win). Not
  live: the GUI (reducer and gateway tests instead) and the older-daemon
  fallback (fake-daemon tests). Next: D3.
- 2026-10-27 — D2 merged (#58). D3 built on `feat/web-graph-snapshot`:
  `graph.js` gains `loadSnapshot`, `applyEventAt`, `loadDetail`, and the
  card helpers, and bounds a timeline's text as the Rust graph does. Change
  from the draft: the page's history request and SSE stream are separate
  connections, so it keeps the events seen while a history loads and
  applies them to that agent alone afterwards; a gap starts over from a
  fresh snapshot instead of skipping ahead. Verified: bun 53 (3 new), full
  gate. Live, on the scratch daemon with the delegating fake model, in
  headless Chromium: the session listed, four cards from the snapshot with
  step and tool counts, a worker's pane said it was loading and then showed
  its whole history; the only page error was the existing
  `/favicon.ico` 404. Not live: the gap restart and the snapshot-failure
  fallback. The plan is complete.
