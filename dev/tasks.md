---
title: Project Tasks
last_updated: 2026-05-15
---

# Project Tasks

## Active

### T-001: Wire SubscriberRegistry to EventBus
- **Status**: pending | **Priority**: high | **Area**: daemon
- **Depends on**: —
- **Desc**: `SubscriberRegistry::fan_out()` exists but is never called.
  TCP event subscribers (`subscribe` RPC) receive zero events.
  Wire it into the daemon's event publication path so that events
  published on the EventBus are forwarded to all registered subscribers.
- **Acceptance**: Opening a subscribe connection on a dedicated TCP
  socket yields events in real-time as tasks are submitted.

### T-002: Implement real cancel/retry in TCP handler
- **Status**: pending | **Priority**: high | **Area**: daemon
- **Depends on**: —
- **Desc**: `handle_cancel_task` and `handle_retry_task` in
  `apps/kxaid/src/handler.rs:182-197` are stubs — they echo the
  task_id string back without sending any `RuntimeCommand`.
  (The HTTP handlers in `http.rs` implement the real logic;
  TCP handlers need the same treatment.)
- **Acceptance**: `cancel_task` RPC sends `RuntimeCommand::CancelTask`
  and updates task state. `retry_task` clones the original task and
  re-submits with a fresh ID.

### T-003: Event filtering in SubscriberRegistry
- **Status**: pending | **Priority**: medium | **Area**: daemon
- **Depends on**: T-001
- **Desc**: `SubscribeFilter` (kind + value) is parsed from the
  subscribe request and stored, but `fan_out()` ignores it and
  forwards all events to all subscribers. Implement filter evaluation
  so subscribers receive only matching events.
- **Acceptance**: A subscriber with `SubscribeFilter { kind: "task", value: task_id }`
  receives only events related to that specific task.

### T-004: GUI build (gpui desktop app)
- **Status**: blocked | **Priority**: medium | **Area**: gui
- **Depends on**: macOS or Linux desktop with X11/Wayland + GPU drivers
- **Desc**: `apps/gui/` is written and compiles conceptually per gpui 0.2
  API docs but cannot build on WSL. Blocked on environment.
  Needs macOS (Xcode + Metal) or Linux desktop (g++, freetype, fontconfig,
  wayland/xkbcommon).
- **Acceptance**: `cargo build -p kxai-gui` succeeds and launches a window.

### T-005: CLI command stubs
- **Status**: pending | **Priority**: medium | **Area**: cli
- **Depends on**: —
- **Desc**: Several CLI commands exist as stubs in `apps/cli/src/commands/`:
  - `trace.rs` — no-op
  - `agent.rs` — no-op
  - `config.rs` — no-op
  - `status.rs` — partial (daemon status via auto-detect)
  - `start.rs` — daemon-style loop (works)
  Needs real implementations or explicit error messages.

### T-006: Dead code cleanup
- **Status**: pending | **Priority**: low | **Area**: all
- **Depends on**: —
- **Desc**: Multiple warnings across all crates:
  - `apps/kxaid/src/handler.rs:68`: unused `send_event` fn
  - `apps/kxaid/src/subscriber.rs:50`: unused `fan_out` method
  - `apps/kxaid/src/config.rs`: unused config fields (`port`, `workers`, `llm_temperature`)
  - `apps/kxaid/src/handler.rs:186`: unused `cmd_tx` param in `handle_cancel_task`
  - `apps/kxai-tui/src/app.rs:14`: unused `Submit` variant in `Mode` enum
  - `apps/kxai-tui/src/app.rs:24`: unused `running_count` field
  - `apps/kxai-cli/src/commands/init.rs:45`: unused `scheduler` field
  - Various unused output formatters in `apps/kxai-cli/src/output/format.rs`

### T-007: Real LLM integration for daemon
- **Status**: pending | **Priority**: medium | **Area**: daemon
- **Depends on**: —
- **Desc**: Daemon currently uses `MockBrain` by default. Daemon config
  and CLI flags support provider selection (`--llm-provider`,
  `--llm-api-key`, `--llm-model`, `--llm-base-url`) and the `create_brain`
  function in `main.rs` wires OpenAI-compatible providers, but the
  worker agent (`MockWorkerAgent`) is a stub that completes instantly.
  Replace with real agent behavior.
- **Acceptance**: `kxaid --llm-provider openai --llm-api-key $KEY` runs
  real AI inferences on submitted tasks.

### T-008: HTTP-TCP parity for daemon features
- **Status**: pending | **Priority**: medium | **Area**: daemon
- **Depends on**: T-002
- **Desc**: The HTTP handlers implement features (like `cancel_task` with real
  `RuntimeCommand::CancelTask`, and `retry_task` with task lookup + re-submit)
  that the TCP handlers lack. HTTP also has SSE, CORS, structured error responses.
  TCP handlers should get the same level of implementation.
- **Acceptance**: Both TCP and HTTP paths produce identical behavior for
  `cancel_task`, `retry_task`, and `list_tasks`.

### T-009: Scheduler — track running + completed tasks
- **Status**: pending | **Priority**: low | **Area**: core
- **Depends on**: —
- **Desc**: `Scheduler::queued_tasks()` only returns queued (pending/runnable)
  tasks. There's no method to get running or completed tasks. The `tasks` map
  in `Runtime` fills this gap but isn't directly queryable via RPC.
  Either extend scheduler or expose the tasks map through the protocol.
- **Acceptance**: A `list_tasks` RPC returns all tasks across all states,
  not just queued ones.

### T-010: Doc sync — aspirational docs vs actual codebase
- **Status**: pending | **Priority**: low | **Area**: docs
- **Depends on**: —
- **Desc**: `docs/architecture.md`, `docs/interaction-model.md`,
  `docs/project-structure.md`, `docs/configuration.md`, and `docs/roadmap.md`
  describe a planned system (agent hierarchy, NATS, PostgreSQL, multi-process)
  that differs significantly from the actual daemon+TCP+client architecture.
  Update to reflect reality while keeping the longer-term vision as "Planned" sections.

## Backlog

### B-001: CLI daemon disconnect reconnect
- **Status**: pending | **Priority**: low | **Area**: cli
- **Desc**: When the daemon goes down, the CLI should detect disconnection
  and either retry or show a clear error with reconnection instructions.

### B-002: OpenAPI spec for HTTP API
- **Status**: pending | **Priority**: low | **Area**: docs
- **Desc**: Generate/author an OpenAPI 3.0 spec for the HTTP API at
  `/api/tasks`, `/api/status`, `/api/events` for tool integration.

### B-003: Daemon process lifecycle
- **Status**: pending | **Priority**: low | **Area**: daemon
- **Desc**: Add PID file, graceful shutdown timeout, health check endpoint,
  and `--daemonize` flag for background operation.

### B-004: Protocol versioning
- **Status**: pending | **Priority**: low | **Area**: shared
- **Desc**: Add a protocol version field to `DaemonInfo` / `RequestEnvelope`
  for forward compatibility detection between daemon and client.
