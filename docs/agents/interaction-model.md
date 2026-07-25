---
title: Interaction Model
tags: [cli, tui, api, daemon, protocol]
related: [../architecture/architecture.md, ../core/workflow.md, ../agents/conversational-agent.md]
glossary: [Daemon, DaemonClient, TCP IPC, SSE, Event Frame]
priority: required
reading_order: 8
---

# Interaction Model

## Design Principle

kxai is a **single daemon process** (`kxaid`) that serves multiple consumer clients over TCP and a loopback HTTP server started with the daemon. Clients discover the daemon via a port file (`.kxai/daemon.json`), open a TCP connection, and exchange length-prefixed JSON frames.

```
                    ┌──────────────┐
                    │   kxaid      │  ← TCP listener (:42137) + loopback HTTP server (:42138)
                    │  (daemon)    │
                    └──────┬───────┘
                           │ TCP (length-prefixed JSON)
              ┌────────────┼──────────────┐
              ▼            ▼              ▼
        ┌──────────┐ ┌──────────┐ ┌──────────────┐
        │ kxai     │ │ kxai-tui │ │ kxai-gui     │
        │ (CLI)    │ │ (TUI)    │ │ (GUI, gpui)  │
        └──────────┘ └──────────┘ └──────────────┘

        HTTP clients → kxaid :42138 → REST API + SSE event stream + SPA dashboard
```

## TCP IPC Protocol

The daemon listens on `127.0.0.1:42137` (configurable). Frames are length-prefixed JSON:

1. Read 4 bytes (u32 LE message length)
2. Read N bytes of UTF-8 JSON
3. Deserialize as `RequestEnvelope` or `ResponseEnvelope`

### Request Format

```json
{
    "id": 1,
    "method": "submit_task",
    "params": { "description": "...", "targets": ["..."], "kind": "implement" }
}
```

### Response Format

```json
{
    "id": 1,
    "result": { "task_id": "task_abc123" },
    "error": null
}
```

Error responses include an `error` string field instead of `result`.

### Supported Methods

| Method | Params | Returns |
|--------|--------|---------|
| `submit_task` | `description`, `targets`, `kind` | `task_id` |
| `list_tasks` | — | `Vec<TaskSummary>` |
| `get_task` | `task_id` | `TaskSummary` |
| `cancel_task` | `task_id` | `cancelled` |
| `retry_task` | `task_id` | `retried`, `new_task_id` |
| `list_agents` | — | `Vec<AgentId>` |
| `kill_agent` | `agent_id` | `killed` |
| `daemon_status` | — | scheduler + event bus stats |
| `subscribe` | `filter`, optional next `cursor` | `subscription_id`, `start_cursor` |
| `unsubscribe` | `subscription_id` | — |
| `get_agent_profiles` | — | `Map<String, AgentProfileEntry>` |

### Event Streaming

The daemon sends the subscribe response before any stream frame. It then
replays retained records from `start_cursor` and continues live:

```json
{
    "subscription_id": 1,
    "cursor": 42,
    "event": { "event": { ... }, "agent_id": null, "timestamp": "..." }
}
```

Filters are `{ "kind": "all", "value": null }`,
`{ "kind": "task", "value": "task_abc" }`, or
`{ "kind": "agent", "value": "agent_xyz" }`.

The cursor belongs to the global retained journal, so filtered streams may
skip cursor values. Live/replay races and recoverable broadcast lag are
deduplicated or repaired by cursor. If the requested range is no longer
retained, the daemon sends a terminal frame:

```json
{
  "subscription_id": 1,
  "gap": {
    "reason": "history_unavailable",
    "requested_cursor": 42,
    "last_delivered_cursor": 41,
    "oldest_available_cursor": 90,
    "next_cursor": 110,
    "resync_required": true
  }
}
```

The client must refresh task/status snapshots before reconnecting; continuing
without a snapshot would falsely present an incomplete event history as
complete.

## CLI (`kxai`)

Primary interface for scripted and interactive use.

### Commands

```
Task Management:
  kxai task create <description> --targets <targets> [--kind] [--connect]
  kxai task list
  kxai task status <task-id>
  kxai task cancel <task-id>
  kxai task retry <task-id>

Agent Management:
  kxai agent list
  kxai agent inspect <agent-id>
  kxai agent kill <agent-id>

Interactive:
  kxai chat [--provider <name>] [--allow-destructive]

Daemon Control:
  kxai start [--port] [--workers] [--repo-path] [--llm-*]

System:
  kxai status
  kxai trace <task-id>
  kxai log <task-id>
  kxai config show
  kxai config validate
  kxai metrics
```

### Task Creation

Tasks can run in two modes:

- **Self-contained** (default): The CLI initializes its own in-process runtime, executes the task, and exits. No daemon needed.
- **Daemon mode** (`--connect`): The CLI submits the task to a running `kxaid` and streams events back.

```
# Self-contained (no daemon needed)
kxai task create "fix typo in handler" --targets src/main.rs

# Daemon mode (requires kxaid running)
kxai task create "add auth" --targets src/auth.rs --connect
```

### Chat

Interactive conversational agent with tool-use capability:

```
kxai chat
kxai chat --provider anthropic --allow-destructive
```

Runs a REPL loop. See [`conversational-agent.md`](conversational-agent.md).

The TUI chat view renders assistant responses with terminal-native rich markdown, including headings, lists, code blocks, links, blockquotes, and tables.

## TUI (`kxai-tui`)

Terminal dashboard built with Ratatui. Connects to a running daemon via auto-discovered port.

### Views

- **Task List** — Table with ID, description, kind, state, created timestamp
- **Task Detail** — Info pane + scrollable 100-event log
- **Chat Mode** — Conversation pane + input pane + collapsible tool call sidebar
- **Node Graph** — Event-backed agent graph with expandable thinking/tool/output details

### Keyboard Shortcuts

| Key | Action |
|-----|--------|
| j/k | Navigate task list |
| Enter | Open task detail |
| Esc | Back to task list |
| r | Retry selected task |
| c | Cancel selected task |
| t | Toggle to chat mode |
| q | Quit |

Auto-refreshes every 5 seconds. Disconnect splash on connection loss.

## GUI (`kxai-gui`)

Desktop application built with Zed's gpui framework. It compiles on the
current Windows gate, but its behavior isolation and meaningful test suite
remain incomplete.

### Views (Implemented)

- App model with `DaemonState` (Disconnected / Connecting / Connected)
- Task list, task detail, submit form, connection splash
- GitHub-dark theme

## HTTP API (REST + SSE)

Every `kxaid` run starts an Axum server on loopback. `--http-port` or
`http_port` changes its port from the default `42138`; it is not an enable
switch.

| Method | Route | Description |
|--------|-------|-------------|
| GET | `/` | SPA dashboard (single HTML page) |
| GET | `/api/tasks` | List all tasks |
| POST | `/api/tasks` | Submit a task (JSON body: `description`, `kind`, `targets`) |
| GET | `/api/tasks/{id}` | Fetch one task summary |
| POST | `/api/tasks/{id}/cancel` | Cancel a task |
| POST | `/api/tasks/{id}/retry` | Retry a task |
| GET | `/api/status` | Daemon status (running/queued tasks, event count, uptime) |
| GET | `/api/events` | SSE event stream |

### SPA Dashboard

The SPA at `/` provides a dark-themed browser dashboard with task list, task
detail, and submit form. It uses the REST API for queries and SSE for
real-time event push.

SSE event IDs are global journal cursors. Browsers reconnect from the cursor
after `Last-Event-ID`; callers may also pass `?cursor=<next>`. If retained
history cannot cover that cursor, the stream emits a terminal `gap` event.
The dashboard refreshes its task snapshot and reconnects at `gap.next_cursor`.

## Event-Driven Control

Advanced users and scripts can subscribe via TCP IPC (`subscribe`) or HTTP
SSE (`/api/events`). TCP `EventFrame` and SSE event data contain the same
cursor-bearing event record. `EventGap` is explicit and requires a task/status
snapshot resynchronization; clients must not treat a gap as a complete event
history.

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | System topology |
| [Conversational Agent](conversational-agent.md) | CLI/TUI chat mode implementation |
| [Configuration](../architecture/configuration.md) | Config file and CLI flags |
| [Glossary](glossary.md) | Protocol and client terminology |
