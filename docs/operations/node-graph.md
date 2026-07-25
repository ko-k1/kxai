---
title: Node Graph
tags: [orchestration, visualization, agents, graph]
related: [../vision/vision.md, ../agents/agent-model.md, ../core/event-system.md]
glossary: [Node Graph, Agent Node, Orchestration, Thinking Step, Tool Call]
priority: required
reading_order: 4
---

# Node Graph — Live Agent Orchestration Visualization

> **🟡 Partial implementation.** Node graph event types (`AgentNodeSpawned`,
> `AgentNodeThinking`, `AgentNodeToolCall`, `AgentNodeOutput`) are added and published
> by the runtime and the TUI has a partial graph renderer. The web dashboard
> and GUI graph renderers are **not yet built**. See
> [`dev/gaps.md`](../../dev/gaps.md) for accurate status.

## Concept

The node graph is the visual heart of kxai's orchestration. Every agent spawned by the system appears as a node in a live graph. Users can see the structure of work being done, inspect each agent's thinking, and watch results stream in real time.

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
| `AgentNodeSpawned` | `id`, `parent_id: Option`, `label`, `task_id` | ✅ Runtime | New node created in the graph |
| `AgentNodeThinking` | `id`, `step` | ✅ `CodeWorkerAgent` observer | Thinking step added per model turn |
| `AgentNodeToolCall` | `id`, `tool`, `args`, `result` | ✅ `CodeWorkerAgent` observer | Tool call recorded (published post-execution) |
| `AgentNodeOutput` | `id`, `summary` | ✅ Runtime | Agent produced final output |

### Future Event Types (not yet implemented)

| Event | Description |
|-------|-------------|
| `AgentNodeStateChanged { id, from, to }` | State transitions (Running→Complete→Failed) |

For coordinator children, `AgentNodeSpawned.parent_id` is populated from the
runtime-validated task owner.

Each consumer builds its own graph model from the event stream. The future
`AgentNodeStore` crate will provide a canonical accumulated graph state.

## UI Implementation

### TUI (kxai-tui)

The TUI renders the graph as a top-down tree layout:

- Agents are rendered as bordered boxes
- Color coding: green (done), yellow (running), red (failed), gray (waiting)
- Arrow keys to navigate between nodes
- Enter to expand selected node:
  - Thinking context panel
  - Tool call history panel
  - Output panel
- Esc to collapse back to graph view
- Live update via daemon event subscription

### Web Dashboard

The SPA dashboard renders the same graph using canvas/SVG:

- Same color coding and interaction model
- Click to select, click again to expand details panel
- Side panel shows full agent context when selected
- Real-time updates via SSE

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Vision](../vision/vision.md) | Chat-first, node-graph visualization philosophy |
| [Agent Model](../agents/agent-model.md) | Agent lifecycle and communication |
| [Event System](../core/event-system.md) | Events that drive the node graph |
