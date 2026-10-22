---
title: Node graph — live agent orchestration visualization
tags: [orchestration, visualization, agents, graph]
related: [../vision/vision.md, ../agents/agent-model.md, ../core/event-system.md]
glossary: [Node Graph, Agent Node, Orchestration, Thinking Step, Tool Call]
priority: required
reading_order: 4
---

# Node graph — live agent orchestration visualization

Status: **Current bounded TUI and web dashboard graphs; the GUI graph
renderer is Future** as of 2026-10-22.

## Concept

The current TUI accumulates agent-node events into a local graph. A node
appears when the runtime publishes `AgentNodeSpawned`; worker thinking/tool
events and the runtime output event update that node. This is an observation
view, not an authoritative agent registry.

The following diagram is a product-direction example, not a claim that the
research/web tools or every depicted agent role exist:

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

The node graph is driven entirely by events — there is no central `AgentNodeStore`.
Consumers accumulate events into their own graph representation. The event types are:

### Event Types (implemented in `Event` enum)

| Event | Fields | Published | Description |
|-------|--------|-----------|-------------|
| `AgentNodeSpawned` | `id`, `parent_id`, `label`, `task_id` | Runtime | New node created in the graph |
| `AgentNodeThinking` | `id`, `task_id`, `step` | `CodeWorkerAgent` observer | Thinking step added per model turn |
| `AgentNodeToolCall` | `id`, `task_id`, `tool`, `args`, `result` | `CodeWorkerAgent` observer | Tool call recorded after execution |
| `AgentNodeOutput` | `id`, `task_id`, `summary` | Runtime | Agent produced final output |

### Future Event Types (not yet implemented)

| Event | Description |
|-------|-------------|
| `AgentNodeStateChanged { id, from, to }` | State transitions (Running→Complete→Failed) |

For coordinator children, `AgentNodeSpawned.parent_id` is populated from the
runtime-validated task owner.

Each consumer builds its own graph model from the event stream. No
`AgentNodeStore` crate or canonical accumulated graph state currently exists.

## UI Implementation

### TUI (koteli)

Current behavior:

- up/down or `j`/`k` selects nodes;
- Enter expands or collapses the selected node;
- expanded nodes show:
  - Thinking context panel
  - Tool call history panel
  - Output panel
- Esc returns to the task list;
- a task-scoped graph filters nodes by task ID;
- live updates arrive through the daemon TCP event subscription;
- the graph retains at most 256 nodes, 100 thinking steps per node, and 100
  tool calls per node;
- states are `Thinking`, `ToolCalling`, and `Completed`. Failed/waiting graph
  states are not represented yet.

### Web Dashboard

Current behavior (`apps/kotelid/web/graph.js` for the model and layout,
`index.html` for the view):

- a task's detail panel has `Events | Graph` tabs; the sidebar `Agents`
  button shows every node across tasks;
- a task's graph holds that task's nodes and their descendants, so a
  coordinator's view includes its child workers, which each run as a task of
  their own;
- nodes are laid out as a top-down tree from `parent_id` and drawn as SVG; a
  node whose parent is not shown is a root;
- clicking a node, or Enter or Space on a focused node, opens a details panel
  with its thinking steps, tool calls, and output;
- states are `thinking`, `calling tools`, `done`, and `failed`. Besides the
  `AgentNode*` events, the end of a node's task settles it: `TaskFailed`, or
  `TaskCompleted` with an error, marks it failed even after its output, and
  a successful `TaskCompleted` marks it done. A coordinator gets no output
  event, so its task's end is what settles it;
- a node's title is its task's description, cut from the middle so sibling
  workers stay distinct, and falls back to the node label;
- the page subscribes from cursor 0 and rebuilds the graph from the daemon's
  retained history (4096 events); when the journal has dropped older events
  it replays from the oldest one still kept. Reconnects resume after the
  last delivered event;
- the graph retains at most 256 nodes, 100 thinking steps per node, and 100
  tool calls per node, as the TUI does.

There is no zoom or pan, and each browser tab builds its own graph.

### GUI

Status: **Future**. The current GPUI client shows task state and
events but has no graph model or renderer.

## Related documents

| Document | Relationship |
|----------|-------------|
| [Vision](../vision/vision.md) | Chat-first, node-graph visualization philosophy |
| [Agent Model](../agents/agent-model.md) | Agent lifecycle and communication |
| [Event System](../core/event-system.md) | Events that drive the node graph |
