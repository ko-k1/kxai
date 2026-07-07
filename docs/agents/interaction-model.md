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

kxai is a **single daemon process** (`kxaid`) that serves multiple consumer clients over TCP and optional HTTP. Clients are stateless — they discover the daemon via a port file (`.kxai/daemon.json`), open a persistent TCP connection, and exchange length-prefixed JSON frames.

```
                    ┌──────────────┐
                    │   kxaid      │  ← TCP listener (:42137) + optional HTTP server (:42138)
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
| `subscribe` | `filter` | event stream (see below) |
| `unsubscribe` | `subscription_id` | — |
| `get_agent_profiles` | — | `Map<String, AgentProfileEntry>` |

### Event Streaming

After `subscribe`, the daemon pushes `EventFrame` messages to the client:

```json
{
    "subscription_id": 1,
    "event": { "event": { ... }, "agent_id": null, "timestamp": "..." }
}
```

Filters: `{ "kind": "all" }` (everything), `{ "kind": "task", "value": "task_abc" }` (specific task), `{ "kind": "agent", "value": "agent_xyz" }` (specific agent).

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

Desktop application built with Zed's gpui framework. Structurally complete but **blocked on build** — requires macOS (Xcode + Metal) or Linux (X11/Wayland with GPU drivers).

### Views (Implemented)

- App model with `DaemonState` (Disconnected / Connecting / Connected)
- Task list, task detail, submit form, connection splash
- GitHub-dark theme

## HTTP API (REST + SSE)

When `kxaid` is started with `--http-port` (or `http_port` in config, default 42138), an Axum HTTP server is available:

| Method | Route | Description |
|--------|-------|-------------|
| GET | `/` | SPA dashboard (single HTML page) |
| GET | `/api/tasks` | List all tasks |
| POST | `/api/tasks` | Submit a task (JSON body: `description`, `kind`, `targets`) |
| POST | `/api/tasks/{id}/cancel` | Cancel a task |
| POST | `/api/tasks/{id}/retry` | Retry a task |
| GET | `/api/status` | Daemon status (running/queued tasks, event count, uptime) |
| GET | `/api/events` | SSE event stream |

### SPA Dashboard

The SPA at `/` provides a dark-themed browser dashboard with task list, task detail, and submit form. It uses the REST API for queries and SSE for real-time event push.

## Event-Driven Control

Advanced users and scripts can subscribe to the daemon's event bus via TCP IPC (`subscribe` method) or HTTP SSE (`/api/events`). Events include task lifecycle events (Created, Running, Passed, Failed, Cancelled), agent events, and system events.

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | System topology |
| [Conversational Agent](conversational-agent.md) | CLI/TUI chat mode implementation |
| [Configuration](../architecture/configuration.md) | Config file and CLI flags |
| [Glossary](glossary.md) | Protocol and client terminology |
