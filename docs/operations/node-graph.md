---
title: Node graph — live agent orchestration visualization
tags: [orchestration, visualization, agents, graph]
related: [../vision/vision.md, ../agents/agent-model.md, ../core/event-system.md]
glossary: [Node Graph, Agent Node, Orchestration, Thinking Step, Tool Call]
priority: required
reading_order: 4
---

# Node graph — live agent orchestration visualization

Status: **Current — bounded TUI, web dashboard, and GUI graphs with steering,
per session ([ADR-0012](../adr/0012-sessions-own-orchestration.md)), a
daemon-owned graph served as snapshots that every client starts from, and the
TUI chat's agent tabs** as of 2026-12-06.

## Concept

The daemon folds agent-node events into one graph, and the TUI, the
dashboard, and the GUI start from its snapshot and follow the live events
([the daemon's graph](#the-daemons-graph)). A node appears when the runtime
publishes `AgentNodeSpawned`; worker thinking/tool events and the runtime
output event update that node. This is an observation view, not an
authoritative agent registry.

The following diagram is a product-direction example, not a claim that
every depicted agent role exists: today's agents are code workers and
coordinators, and a session's chat agent as the root.

```
┌─────────────────────────────────────────────────────┐
│  User: "research auth protocols and implement one"  │
├─────────────────────────────────────────────────────┤
│                                                      │
│  ┌──────────┐     ┌──────────────┐                   │
│  │  Planner  │────▶│  Researcher   │                   │
│  │ (done)   │     │ (thinking...) │                   │
│  └──────────┘     └──────┬───────┘                   │
│                          │                            │
│          ┌───────────────┼───────────────┐            │
│          ▼               ▼               ▼            │
│  ┌────────────┐  ┌────────────┐  ┌────────────┐      │
│  │ WebSearch  │  │  WebFetch  │  │  Analyze   │      │
│  │  (done)   │  │  (done)    │  │ (running)  │      │
│  └────────────┘  └────────────┘  └────────────┘      │
│                                                      │
│          ▼                                            │
│  ┌──────────────┐                                     │
│  │  Implement   │ (waiting)                           │
│  └──────────────┘                                     │
└─────────────────────────────────────────────────────┘
```

## Data Model

The node graph is driven entirely by events. The daemon folds them into its
own graph for its whole life and serves it ([the daemon's graph](#the-daemons-graph));
each client still folds them into its own representation. The event types are:

### Event Types (implemented in `Event` enum)

| Event | Fields | Published | Description |
|-------|--------|-----------|-------------|
| `AgentNodeSpawned` | `id`, `parent_id`, `label`, `task_id` | Runtime | New node created in the graph |
| `AgentNodeThinking` | `id`, `task_id`, `step` | `CodeWorkerAgent` observer | Thinking step added per model turn |
| `AgentNodeToolCall` | `id`, `task_id`, `tool`, `args`, `result` | `CodeWorkerAgent` observer | Tool call recorded after execution |
| `AgentNodeOutput` | `id`, `task_id`, `summary` | Runtime | Agent produced final output |
| `AgentNodeMessage` | `id`, `task_id`, `role`, `content` | `CodeWorkerAgent` | One conversation message: the task prompt (`task`), a turn's content (`assistant`), or a steering message (`human`); at most 16 KiB of text |
| `AgentNodeControl` | `id`, `task_id`, `mode` | `CodeWorkerAgent` | Steering mode changed ([steering](../agents/interaction-model.md#steering-a-worker)) |
| `AgentNodeApproval` | `id`, `task_id`, `call_id`, `tool`, `args`, `state` | `CodeWorkerAgent` | A controlled worker's tool call is `pending`, `approved`, or `denied` |
| `ChatTurnStarted` | `session`, `turn_id` | Daemon `ChatService` | A daemon agent turn of chat session `session` (the conversation id) started; `turn_id` is its chat session id. Ids only, no chat content |
| `ChatTurnAwaiting` | `session`, `turn_id`, `tool?` | Daemon `ChatSession` | That turn parked a tool call for a human to approve (`tool`: its name, never its arguments), or, without `tool`, the call ran, was denied, or expired. The turn's end clears it too |
| `ChatTurnEnded` | `session`, `turn_id`, `outcome` | Daemon `ChatSession` | That turn ended, exactly once, `completed`, `failed`, or `interrupted` |

The two `ChatTurn*` events carry no task or agent id, so task- and
agent-filtered subscriptions (`koteli-cli trace`) never receive them.
Plain completions (`chat.session.start`) are not agent turns and publish
neither.

### Agent metrics

Every graph also reads two events keyed by `agent_id`, which is the node's
id (each attempt at a task is a new agent):

- `LLMCallCompleted`, which a worker publishes once per model call: its
  usage tokens add to the node's token count and call count, so a running
  agent's count grows. A call whose usage the provider estimated marks the
  count with `~`.
- `AIThinkCompleted`, once the run finishes: its model and wall time, and
  its token total when that is larger than the summed calls. The values are
  set, not added: the total covers the calls, and older daemons publish it
  twice for the same run.

Cards show `1.2k tok · 4.1s`; an agent's pane shows `2 model calls ·
1.2k tokens · <model> · 4.1s`. Agents that call no model (coordinators) and
session roots show neither. Nothing aggregates metrics beyond one agent.

State transitions have no graph event of their own: clients read an agent's
state from the events above and, for the durable lifecycle, from
`AgentLifecycleChanged`
([execution runtime](../core/execution-runtime.md#lifecycle)).

For coordinator children, `AgentNodeSpawned.parent_id` is populated from the
runtime-validated task owner.

Each client builds its own graph model from the event stream; the daemon
keeps the canonical one.

## The daemon's graph

The daemon keeps one agent graph (`GraphService` in
`crates/application/src/daemon/graph.rs`, the `koteli-graph` model). It folds
every event from the oldest the journal keeps at startup until it stops, so an
agent stays in it after the journal (4096 events) has dropped the event that
announced it.

It is kept between daemon runs in
`~/.koteli/runtime/<project-hash>/agent-graph.json` (daemons without a koteli
home, such as tests, keep nothing). The daemon stores it at shutdown, after
the runtime has stopped and the graph has folded the stop's own events, and
starts the next run's graph from it. The file holds `version` (1), the
snapshot, and the details of the newest cards whose timelines fit in 16 MiB
of text in all; older cards are stored without timelines and come back with a
partial history. Cursors are stored as 0 and running chat turns are left
out, since the next run's journal starts over and the stop ended the turn.
An agent still running when the daemon stopped comes back failed, with its
lifecycle cancelled. The file is history only: one that is missing,
unreadable, or of another version is logged and ignored, never migrated. A
daemon that is killed instead of stopped keeps the previous run's file.

- `graph.snapshot` (TCP) and `GET /api/graph` (HTTP) return every card and
  session: `next_cursor`, the first event cursor the snapshot does not
  reflect; `complete`; `sessions`, each with its title, task counts, running
  turn, and last turn outcome; and `nodes`, one card per agent with its
  title, parent, task, session, state, control mode, whether it can be
  steered, latest line, pending approval, step and tool call counts, and
  metrics. To keep a view
  current, subscribe to events from `next_cursor`: nothing is missed or
  applied twice.
- `graph.node { id, min_cursor? }` and `GET /api/graph/nodes/{id}?min_cursor=`
  return one agent's card, its timeline (each entry tagged by `kind`:
  `thinking`, `tool`, `output`, `message`, `control`, `approval`,
  `settled`), and `next_cursor`, the first event the detail does not
  reflect. With `min_cursor` the daemon first waits, up to 2 s, until its
  graph has folded every event before it. The id is an agent id with or
  without its `agent-` prefix; an unknown agent is `NotFound` (404), a
  malformed id invalid input (400).
- Cards and timelines come apart because a whole graph can hold more text
  than one frame (16 MiB) carries.
- `complete` is false when the fold missed events (the journal no longer
  held them when it got there), so some agents may lack steps or be absent.
- Sessions and their titles come from the task list, read per request.
- The bounds are the clients': 256 nodes (the oldest done or failed node
  dropped first, so running agents and those waiting for a human stay; the
  oldest of all only when every node is live), 100
  thinking steps and 100 tool calls per node, and per node a timeline of at
  most 300 entries and 256 KiB of text, the oldest dropped first except the
  task prompt, which names the worker.

The TUI and GUI start from it (`AgentGraph::from_snapshot`) and subscribe
from its `next_cursor`. Their cards are whole from the start, but a node's
pane holds only what happened after the snapshot until the client loads its
history: opening the pane asks `graph.node` with `min_cursor` at the first
event the client's relay has not passed on yet. The relay asks, so the
detail arrives right after those events and covers every one of them;
`load_detail` swaps it in, and `apply_at` skips the node's events before the
detail's `next_cursor` that arrive afterwards. A detail behind the relay is
refused (open the pane again). The pane says it is loading until then.
Against a daemon without the graph API, both rebuild their graph from the
retained journal as before.

The dashboard does the same in JavaScript (`loadSnapshot`, `applyEventAt`,
`loadDetail` in `graph.js`), with one difference: its history request and
its SSE stream are separate connections, so the page keeps the events that
arrive while a history loads and applies them to that agent afterwards,
past those the history already holds.

## Sessions

A chat session is the frame of the graph
([ADR-0012](../adr/0012-sessions-own-orchestration.md)). A session's graph
has the session's chat agent as its root card; the agents of the tasks it
delegated hang from the root, and the workers a coordinator spawned hang
from the coordinator. Clients learn each task's session from the task list
(`TaskSummary.session` and `parent_id`), so a card hangs from the agent that
spawned it, else from its task's session root. A root is titled by the
session's first delegated task, or `Chat session` before it has one.

Clients also learn sessions from the `ChatTurn*` events, so a chat is listed
from its first turn, after the sessions that have tasks. Every client gives a
root the same state (`SessionRoot::state` in `crates/graph`, `rootState` in
`graph.js`): `waiting for approval` while its running turn waits for a human
to approve a tool call (the snapshot's `awaiting_approval` names the tool),
else `turn running` while a turn runs, else `working` while any of its tasks
is open, else `turn failed` or `interrupted` when its last turn ended so,
else `idle`. Only the client running the chat can answer the approval; the
others show that it waits. A client that runs the chat itself shows its own turn
as running a moment before the start event arrives. Each client remembers
the turns of at most 256 sessions.

Three scopes exist: a session's graph; one task's agents and their
descendants (no root); and the overview, which shows every agent with one
root per session that has agents on the canvas. Agents whose task has no
session stand alone as roots.

## UI Implementation

### TUI (koteli)

Current behavior (the shared model in `crates/graph`; `apps/tui/src/model/graph.rs`
for selection and panes, `graph/canvas.rs` for geometry in cells,
`view/tasks/graph.rs`, `update/graph.rs`; `view/chat/agent_tabs.rs` for the
chat's agent tabs):

- `/graph` or Ctrl+G in a chat opens that chat's session graph (a chat that
  has not started a conversation opens the overview); in a session graph `g`
  switches to the overview, and `g` from the task menus opens the selected
  task's canvas;
- the canvas has box-drawn cards (title, node label, state, then tokens and
  run time right of the state when the row has room, newest step, and step
  and tool counts on the bottom border)
  with a `parent` port `●` on the left border and a `spawn` port on the
  right, and elbow wires from a parent's `spawn` port to its children's
  `parent` ports, coloured by the child's state; cards start in a tree that
  grows to the right;
- the mouse drags a card (which selects it and raises it), drags empty
  canvas to pan, and scrolls (Shift for sideways); a click opens the agent
  pane. Keys: `j`/`k` select, Enter opens the pane, `H`/`J`/`K`/`L` move
  the selected card, `h`/`l`/←/→ and PgUp/PgDn pan, `z` collapses the card,
  `0` returns to the tree layout, Tab moves between canvas and pane, Esc
  closes the pane and then returns to chat;
- placed cards, collapsed cards, and the view are kept per view (session,
  task, or overview) for the TUI session;
- the root card is the session's chat agent (tag `chat`; its state as in
  [Sessions](#sessions); task counts on its bottom border). Its pane lists the
  tasks the session delegated, children under their parent. When this TUI
  runs that chat, Tab goes to the chat's composer to ask it, and Alt+i
  interrupts the running turn as the chat's own interrupt does (cancelling
  it in the daemon); otherwise the pane says the chat is not open here;
- the agent pane on the right shows the agent's conversation, thinking,
  tool calls, approvals, output, and steering, newest at the bottom (PgUp
  and PgDn scroll it). For a running worker it steers
  ([steering](../agents/interaction-model.md#steering-a-worker)): typing
  writes to the composer and Enter sends `ask` (Shift+Enter breaks the
  line), Alt+i interrupts, Alt+c takes control, Alt+r releases, and Alt+a
  and Alt+d approve or deny the call that waits (the draft is the reason).
  The pane says a control was sent until the worker's mode changes. A card
  whose worker waits for a human gets a heavy border and says `needs you`;
- a chat whose session has agents shows tabs right-aligned on its composer's
  top row, as text with no background of their own: `main` (the chat's own
  agent, as other harnesses name it), then one per agent of the session graph
  in spawn order, named by its title cut from the middle. The tab of an agent
  at work, and `main` while its turn runs, runs the chat's thinking shimmer
  across its title: over the accent on the tab shown, in the chat's own
  thinking colours on the others. An agent that waits for a human says `!`, a
  finished one `✓`, a failed one `✗`, in their own colours. The tab shown is
  all accent, its title and its underline, whatever its state; the others
  are muted, or in the warning colour while they wait for a human. A hovered
  tab brightens its text as a tool call's fold row does. Tabs that do not fit are counted as `+N`,
  keeping `main`, the tab shown, and the agents at work first. Clicking an
  agent's tab shows the agent in the transcript's place as the chat shows
  itself, under a head with its title, state, and metrics: its task as a
  prompt, its replies in markdown, its reasoning as folded thought rows, and
  its tool calls as tool rows with their output, which open and close, scroll,
  and copy as the chat's do; approvals, steering, and its end read as grey
  lines. Its history loads as the pane's does, a tool call shows once it
  finished, and `Ctrl+G` opens the graph to steer it. Clicking `main`, or
  sending a message, shows the chat's transcript again, each kept where it
  was scrolled. A chat that has delegated nothing shows no tabs;
- a task-scoped canvas holds the task's nodes and their descendants;
- updates arrive through the daemon TCP event subscription, and a task's
  end settles its nodes as done or failed; a step a worker reports after
  that joins its timeline without reopening it. Each connect, reconnects
  included, starts a fresh graph from the daemon's snapshot
  ([the daemon's graph](#the-daemons-graph)), so agents of tasks that ran
  before the TUI started are shown, and subscribes from its `next_cursor`.
  Against a daemon without the graph API, the TUI notes where live events
  begin (a live subscription's `start_cursor`) and subscribes from cursor 0
  instead: the retained history rebuilds the graph, and only later events
  refresh the task list, count tokens, and reach the event log. When older
  history is gone it resumes once at the oldest kept event;
- the graph retains at most 256 nodes (finished ones dropped first), 100
  thinking steps, 100 tool calls, and 300 pane entries holding at most
  256 KiB of text per node.

### Web Dashboard

Current behavior (`apps/kotelid/web/graph.js` for the model and layout,
`index.html` for the view):

- the sidebar lists the chat sessions named by the task list or a turn,
  newest first (title, short id, task count, root state); a session opens its
  graph. A task's detail panel has `Events | Graph` tabs; the sidebar
  `Overview` button shows every agent under its session's root;
- the root card is the session's chat agent (tag `chat`), with its state as
  in [Sessions](#sessions). It is view-only:
  its pane lists the delegated tasks and says to ask or interrupt the chat
  in the TUI, because chat calls are TCP-only. The toolbar offers no cancel
  or retry for it;
- a task's graph holds that task's nodes and their descendants, so a
  coordinator's view includes its child workers, which each run as a task of
  their own;
- each agent is a card on a canvas with a dotted grid: a header with a
  collapse arrow, the title, and the node label as a tag; a row with the
  `parent` and `spawn` ports and the state; and a body with the newest step
  or output, the step and tool-call counts, and tokens and run time;
- cards start in a tree that grows to the right from `parent_id`, and a
  wire runs from a parent's `spawn` port to the child's `parent` port,
  coloured by the child's state; a node whose parent is not shown is a root;
- dragging a card moves it and selects it; dragging empty canvas pans; the
  wheel zooms around the cursor (0.25–2×); `Fit` shows every card and
  `Re-layout` puts every card back in the tree. Arrow keys move a focused
  card (16 px, 64 px with Shift), `+`/`-` zoom, and Escape closes the pane.
  A new card takes its tree position and never moves a card the user placed;
- Tab walks the cards in tree order (each root, then its children's
  subtrees from the top), whatever order they arrived in, and a card that
  keyboard focus reaches out of sight is panned into view; a mouse press
  does not move the view;
- a visually hidden status region tells a screen reader `<title> needs you`
  when a worker starts to wait for a human, once per wait. Waits already
  under way when the graph loads are not announced, nor any while the page
  rebuilds its graph from the event history (no snapshot). Under
  `prefers-reduced-motion: reduce` the page has no transitions;
- placed cards, collapsed cards, and the view are kept per view (session,
  task, or overview) in `sessionStorage`, so they last for the browser tab;
- the selected card gets a toolbar: center, collapse, cancel task, retry
  task, and open agent;
- clicking a card, or Enter or Space on a focused card, opens the agent pane
  on the right: everything the agent did in order (thinking steps, tool
  calls with arguments and results, its conversation and steering, output,
  and its task's end), at most 300 entries;
- for a running worker the pane steers it
  ([steering](../agents/interaction-model.md#steering-a-worker)): a composer
  sends `ask` (Enter sends, Shift+Enter breaks the line), `Interrupt`,
  `Take control`, and `Release` buttons follow its mode, and a tool call
  waiting for a decision shows `Approve` and `Deny` with an optional reason.
  A card whose worker waits for a human says `needs you`. A coordinator
  takes no messages; its pane says to open one of its workers;
- states are `thinking`, `calling tools`, `done`, and `failed`; a node whose
  agent's lifecycle (`AgentLifecycleChanged`) is `waiting`, a parent paused
  on its sub-agents, says `waiting for sub-agents` until it runs again or
  settles. The card carries the lifecycle as an optional `lifecycle` field
  (absent from older daemons); `koteli-cli agent inspect` prints it as
  `Lifecycle`; the web dashboard folds the same event in `graph.js`. Besides the
  `AgentNode*` events, the end of a node's task settles it: `TaskFailed`, or
  `TaskCompleted` with an error, marks it failed even after its output, and
  a successful `TaskCompleted` marks it done. A coordinator gets no output
  event, so its task's end is what settles it. A settled node keeps its
  state: a worker can still report a step after its task ended (a sibling's
  failure ends the task mid-turn), and that step joins its timeline without
  reopening it or offering steering;
- a node's title is its task's description, cut from the middle so sibling
  workers stay distinct, and falls back to the node label;
- the page starts from the daemon's graph (`GET /api/graph`) and subscribes
  from its `next_cursor`; an agent's pane loads its history when it opens
  ([the daemon's graph](#the-daemons-graph)). Reconnects resume after the
  last delivered event; a history gap starts over from a fresh snapshot.
  Should the snapshot fail, the page subscribes from cursor 0 and rebuilds
  the graph from the retained history (4096 events), replaying once from the
  oldest event still kept;
- the graph retains at most 256 nodes (finished ones dropped first), 100
  thinking steps and 100 tool calls per node, and per node a timeline of at most 300 entries and 256 KiB of
  text, as the TUI does.

Each browser tab builds its own graph and keeps its own card positions.

### GUI

Current behavior (`crates/graph` for the model, `apps/gui/src/graph.rs` for
the canvas in pixels, `model.rs` for the reducer, `graph_view.rs` for the
view):

- three ways in: `Agent graph` in the sidebar shows every agent under its
  session's root; a conversation's `Graph` button shows that chat's session; a
  task's `Graph` button shows the task and its descendants;
- cards and wires follow the TUI's rules (the shared `tree_slots`): a tree
  growing to the right, a curved wire from a parent's right edge to the
  child's left edge, coloured by the child's state. A card shows the title,
  the node label as a tag, the state (`needs you` when the worker waits for
  a human, `waiting for sub-agents` when a parent waits on them), the newest step or output, and the step and tool counts with
  tokens and run time;
- the root card is the session's chat agent (tag `chat`). For a conversation of
  this window it shows the turn (`turn running`, `needs approval`), else its
  state as in [Sessions](#sessions); the pane of a chat that runs elsewhere
  names that state too;
- dragging a card moves it, dragging empty canvas or the wheel pans, and
  `Re-layout` puts every card back. The toggle in a card's top-right corner
  (or `Z`) collapses it to its title row, with its state as a dot; it keeps
  its place in the tree. Placement, collapsed cards, and pan are kept per
  view for the window's lifetime, and `Re-layout` keeps cards collapsed;
- keys, while the canvas has focus: `Tab` and `Shift+Tab` select the next
  or previous card in layout order (wrapping) and pan it into view, `Enter`
  opens its pane (and puts the typing in the composer for a worker that
  takes messages), arrow keys move the selected card 16 px (`Shift` 64 px),
  and `Escape` closes the pane, then drops the selection;
- clicking a card opens its pane: an agent's timeline (task, thinking, tool
  calls with results, its conversation, steering, approvals, output, and
  its task's end), or for a root card the session's task counts with `Open
  conversation`, `Stop` while the conversation's turn runs, and `Conversation graph` from the
  overview;
- the pane steers a running worker through `agent.steer`, as the TUI, web, and
  `koteli-cli agent steer`
  panes do: `Interrupt`, `Take control`, and `Release` as its mode allows;
  `Approve` and `Deny` with the tool call that waits; and a composer whose
  `Enter` sends a message (`Deny` sends the draft as its reason). `Alt+I`,
  `Alt+C`, `Alt+R`, `Alt+A`, and `Alt+D` do the same from the canvas or the
  composer. A sent mode change shows a note until the worker reports its
  next mode, and a refused one shows the daemon's error. A coordinator's
  pane says to open one of its workers; a finished worker has no controls.
  A draft belongs to its worker and is cleared when the pane changes cards;
- the window starts from the daemon's snapshot and subscribes from its
  `next_cursor`, loading an agent's history when its pane opens
  ([the daemon's graph](#the-daemons-graph)); against a daemon without the
  graph API it subscribes from cursor 0 and rebuilds the graph from the
  retained history, resuming once at the oldest kept event when older ones
  are gone. A reconnect starts again. Task events refresh the task list
  (one refresh at a time), which names each task's session;
- GUI conversation ids are UUIDs, so each conversation has a graph view;
- a screen reader cannot read the canvas: GPUI 0.2 has no accessibility
  API, so cards are drawn but not exposed. The keys above still work.

## Related documents

| Document | Relationship |
|----------|-------------|
| [Vision](../vision/vision.md) | Chat-first, node-graph visualization philosophy |
| [Agent Model](../agents/agent-model.md) | Agent lifecycle and communication |
| [Event System](../core/event-system.md) | Events that drive the node graph |
