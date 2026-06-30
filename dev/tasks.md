---
title: Project Tasks
last_updated: 2026-05-16
---

# Project Tasks

## Active

### T-027: WorkerAgent refactor — shared tool loop and repository tools
- **Status**: ✅ done | **Priority**: high | **Area**: agents
- **Depends on**: T-019, T-020, T-021, T-024
- **Desc**: Replaced the mixed-responsibility `MockWorkerAgent` module with a
  maintainable `WorkerAgent` pipeline. Extracted common tool-loop behavior into
  `kxai-core`, added repository-backed tools for worker execution, kept task
  write-scope enforcement, and updated docs to match the implementation.
- **Acceptance**: Worker behavior has tests for text responses, tool calls,
  write-scope denial, unknown tools, and output change tracking. Chat and
  worker execution both use the shared loop. `cargo test --workspace --exclude kxai-gui`
  passes.

### T-001: Wire SubscriberRegistry to EventBus
- **Status**: ✅ done | **Priority**: high | **Area**: daemon
- **Depends on**: —
- **Desc**: Added `record_tx` broadcast channel to `EventBus` — `publish()` now sends
  full `EventRecord` on `record_tx` after storing in log. `SubscriberRegistry::spawn_fan_out()`
  subscribes to `subscribe_records()` and forwards all events to TCP subscriber channels.
- **Acceptance**: Opening a subscribe connection on a dedicated TCP
  socket yields events in real-time as tasks are submitted.

### T-002: Implement real cancel/retry in TCP handler
- **Status**: ✅ done | **Priority**: high | **Area**: daemon
- **Depends on**: —
- **Desc**: `handle_cancel_task` parses task_id, sends `CancelTask` via
  `cmd_tx`. `handle_retry_task` looks up original task in `state.tasks`,
  clones it with fresh ID + `Pending` state, submits via `SubmitTask`.
- **Acceptance**: `cancel_task` RPC sends `RuntimeCommand::CancelTask`
  and updates task state. `retry_task` clones the original task and
  re-submits with a fresh ID.

### T-003: Event filtering in SubscriberRegistry
- **Status**: ✅ done | **Priority**: medium | **Area**: daemon
- **Depends on**: T-001
- **Desc**: `SubscribeFilter` (kind + value) is parsed from the
  subscribe request and stored. `spawn_fan_out()` evaluates
  `filter.matches(&record)` before forwarding — subscribers receive
  only events matching their filter.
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

### T-005: CLI command stubs → real implementations
- **Status**: ✅ done | **Priority**: medium | **Area**: cli
- **Depends on**: —
- **Desc**: All CLI commands in `apps/cli/src/commands/` now have real implementations:
  - `trace.rs` — subscribes to daemon events for a task, prints until terminal event. `log` adds timestamps. `metrics` calls `daemon_status()`.
  - `agent.rs` — `list` calls daemon `list_agents()`. `kill` calls `kill_agent()`. `inspect` remains a stub (no RPC exists yet).
  - `config.rs` — `show` reads and displays `.kxai/kxai.toml`. `validate` checks TOML parse validity.
  - `status.rs` — connects to daemon, displays running/queued tasks, total events, uptime in table.
  - `start.rs` — daemon-style loop (works).
  - `chat.rs` — interactive readline session with inline tool call display.

### T-006: Dead code cleanup
- **Status**: ✅ done | **Priority**: low | **Area**: all
- **Desc**: All 14+ compiler warnings fixed. Removed `send_event`, `fan_out`,
  `JsonOutput`, `print_json`, `print_key_value`, `SummaryBuilder`, `running_count`,
  unused config fields, unused imports. `Mode::Submit` kept with `#[allow(dead_code)]`.
  `cmd_tx` param prefixed with `_`.

### T-007: Real LLM integration for daemon
- **Status**: ✅ done | **Priority**: medium | **Area**: daemon
- **Depends on**: —
- **Desc**: Added `PROVIDER_PRESETS` (12 providers) with per-provider
  defaults, `resolve_api_key()` helper for env var fallback,
  native `AnthropicBackend`/`GeminiBackend` branches (renamed from Brain),
  and provider presets lookup in the catch-all path. Daemon now supports
  all 12 providers.
- **Acceptance**: `kxaid --llm-provider anthropic --llm-api-key $KEY`
  and all other 11 providers work with correct defaults and env vars.

### T-008: HTTP-TCP parity for daemon features
- **Status**: ✅ done | **Priority**: medium | **Area**: daemon
- **Depends on**: T-002
- **Desc**: TCP handlers now implement `cancel_task` (sends `RuntimeCommand::CancelTask`)
  and `retry_task` (looks up original task, clones with fresh ID + Pending state,
  submits via `RuntimeCommand::SubmitTask`). Both return structured JSON responses.
  HTTP retains SSE, CORS, and the SPA dashboard as additional features.
- **Acceptance**: Both TCP and HTTP paths produce identical behavior for
  `cancel_task`, `retry_task`, and `list_tasks`.

### T-009: Scheduler — track running + completed tasks
- **Status**: ✅ done | **Priority**: low | **Area**: core
- **Depends on**: —
- **Desc**: `DaemonState.tasks` (an `Arc<RwLock<HashMap<TaskId, Task>>>`) exposes all
  tasks across all states to both TCP handler `list_tasks` / `get_task` and HTTP
  `GET /api/tasks`. This bypasses the scheduler's queue-only view. Scheduler
  still tracks `running_tasks` / `completed_tasks` internally for DAG resolution.
- **Acceptance**: A `list_tasks` RPC returns all tasks across all states,
  not just queued ones.

### T-010: Doc sync — project-structure + conversational-agent
- **Status**: ✅ done | **Priority**: low | **Area**: docs
- **Depends on**: —
- **Desc**: `docs/project-structure.md` updated to match current layout (fs_repo/ module dir,
  workspace deps cleanup, semantic crate). `docs/agents/conversational-agent.md` added
  with implementation-ready detail.

### T-011: ContentStore — content-addressed blob layer
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: —
- **Desc**: Implement `ContentStore` trait + `FsContentStore`. Blake3-hash-keyed,
  flat `.blob` directory. Dedup: same content → same `BlobId` → one file on disk.
- **Acceptance**: `store_blob` / `load_blob` round-trips. Duplicate content creates one blob file.

### T-012: TreeStore — immutable directory tree
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-011
- **Desc**: `TreeStore` maps `BTreeMap<Path, BlobId>` → content-addressed `TreeId`.
  `diff(a, b)` returns additions/modifications/deletions. Deterministic: same entries → same hash.
- **Acceptance**: `diff()` correctly identifies changes. Serialization is canonical.

### T-013: SnapshotStore — atomic state transitions + rollback
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-012
- **Desc**: `snapshot(scope) → Id`, `apply(id)`, `commit(tree_id) → CommitId`, `rollback(id)`.
  All files written to temp first, then `rename()` atomically. Commit chain for navigation.
- **Acceptance**: `apply` is crash-safe. `rollback` fully restores. `commit` creates permanent ref.

### T-014: Wire SnapshotStore into FilesystemRepository
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-013
- **Desc**: Replace in-memory `snapshots`/`commits` HashMaps with ContentStore+SnapshotStore.
  Make `rollback` real (currently `RollbackFailed` stub). `write_file` uses atomic temp+rename.
- **Acceptance**: `snapshot → write → rollback` restores original files exactly. Crash-safe writes.

### T-015: Capability enforcement layer at Repository
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-014
- **Desc**: `CapabilityEnforcer` wraps a `Repository`. Checks `ResourcePattern` + `Action` on every
  read/write/delete before delegating. Wired into `MockWorkflowDriver::complete_task`.
- **Acceptance**: Agent without `Write` on `src/**` is denied. Violations logged with agent+path.

### T-016: Sandbox integration test
- **Status**: ✅ done | **Priority**: medium | **Area**: all
- **Depends on**: T-015
- **Desc**: Full flow: snapshot → apply changes → commit → rollback → verify files match original.
  Test capability deny, atomic-write crash safety, rollback correctness.
- **Acceptance**: `cargo test --workspace` green. Full end-to-end sandbox test passes.

### T-017: Project isolation — remove build gates, dead crates, external deps at runtime
- **Status**: ✅ done | **Priority**: high | **Area**: all
- **Desc**: Removed `KXAI_LIB_SEARCH_PATH` build gate (`crates/shared/build.rs`),
  removed `kxai-semantic` from workspace members, config file moved to
  `.kxai/kxai.toml` at project root (daemon + CLI), `CommandValidationPipeline`
  gracefully degrades when `cargo` is not on `$PATH`.
- **Acceptance**: `cargo build --workspace --exclude kxai-gui` succeeds without
  any env vars. `cargo test --workspace --exclude kxai-gui` passes.
  Daemon reads `.kxai/kxai.toml` from project root. CLI merges `.kxai/kxai.toml` with CLI args.

### T-018: Docs — conversational agent architecture
- **Status**: ✅ done | **Priority**: high | **Area**: docs
- **Depends on**: —
- **Desc**: Created `docs/agents/conversational-agent.md` (full architecture: Tool trait,
  ChatEvent stream, ChatConfig, ConversationalAgent loop, 7 built-in tools, 
  visibility levels, undo system). Created `docs/adr/0004-conversational-agent.md` (decisions).
  Updated glossary, INDEX, architecture.md, roadmap.md with new terms and entries.
- **Acceptance**: All docs are consistent. INDEX.md has entries for both new docs.
  Glossary defines Tool, ToolCall, ToolDef, ToolResult, ChatEvent, ChatConfig,
  Chat Session, ConfirmationRequest, ConversationalAgent, Conversation Turn.

### T-019: Core types — Tool trait + ChatEvent + ChatConfig
- **Status**: ✅ done | **Priority**: high | **Area**: core
- **Depends on**: T-018
- **Desc**: Implemented `Tool` trait (`ToolDef`, `ToolCall`, `ToolResult`) in
  `crates/core/src/tool.rs`. Implemented `ChatConfig`, `ChatEvent`, `ChatResponse`,
  `ConversationalAgent` (full tool loop with destructive confirmation) in
  `crates/core/src/chat.rs`. `ChatBackend` trait with `tools: &[ToolDef]` param.
- **Acceptance**: ConversationalAgent handles multi-turn tool loops with
  confirmation gating for destructive tools.

### T-020: Backend tool support — tools on Conversation
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-019
- **Desc**: Added `tools: Vec<ToolDef>` field to `Conversation`. Added
  `tool_calls: Vec<ToolCall>` field to `Response`. Provider backends
  render tools in native format and parse tool calls from responses.
- **Acceptance**: All 5 backends (mock, anthropic, gemini, openai-compat, opencode)
  compile and populate tool_calls correctly.

### T-021: Non-destructive tools
- **Status**: ✅ done | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-020
- **Desc**: Implemented `search_files` (glob), `grep_code` (regex), `read_file` (tokio::fs).
  `builtin_tools()` factory in `chat_tools/mod.rs`.
- **Acceptance**: Each tool callable with expected args.

### T-022: CLI chat command
- **Status**: ✅ done | **Priority**: high | **Area**: cli
- **Depends on**: T-021
- **Desc**: `apps/cli/src/commands/chat.rs` — stdin readline, ChatEvent stream renderer,
  inline tool call display, confirm prompt. Registered in mod.rs and main.rs with full arg parsing.
- **Acceptance**: `cargo run -p kxai-cli -- chat --provider mock` starts interactive session.

### T-023: Destructive tools + undo
- **Status**: partial | **Priority**: high | **Area**: infrastructure
- **Depends on**: T-022
- **Desc**: `write_file` (with is_destructive flag, create_parents support), `run_command` (with timeout).
  `run_coding_task` deferred (requires child WorkerAgent spawning). Undo system not yet built.
- **Acceptance**: write_file writes content. run_command executes with timeout. Both marked is_destructive.

### T-024: Full provider tool calling
- **Status**: ✅ done | **Priority**: medium | **Area**: infrastructure
- **Depends on**: T-021
- **Desc**: Native `tool_use` for Anthropic, `functionCall` for Gemini, `tool_calls` for
  OpenAI-compat backends. `is_destructive` field on `ToolDef` for tool-level metadata.
- **Acceptance**: Each backend correctly renders tool defs and parses tool calls from API responses.

### T-025: TUI chat mode
- **Status**: ✅ done | **Priority**: medium | **Area**: tui
- **Depends on**: T-022
- **Desc**: New `Mode::Chat` in `apps/tui/src/app.rs`. Conversation pane, input pane,
  collapsible tool log sidebar. Event routing for ChatEvent stream.
- **Acceptance**: Full TUI chat experience with expandable tool calls.

### T-026: Doc sync — remaining aspirational docs (architecture, config, interaction, roadmap)
- **Status**: ✅ done | **Priority**: low | **Area**: docs
- **Depends on**: T-010
- **Desc**: Four docs still describe a planned system different from the current codebase:
  - **`docs/architecture/architecture.md`** — Rewrite from 3-layer hierarchy (Root→Lead→Worker) to
    actual daemon+TCP+HTTP+client architecture. Drop agent types that don't exist (Planner, Backend,
    Frontend, Reviewer, Tester). Describe EventBus, Runtime, Scheduler, Repository as they are.
  - **`docs/architecture/configuration.md`** — Replace deeply nested toml with current flat
    `.kxai/kxai.toml` (`[system]`, `[llm]`, `[server]`). Remove `KXAI_LIB_SEARCH_PATH` reference
    (build gate was removed). Update validation examples to match current `DaemonConfig` struct.
  - **`docs/agents/interaction-model.md`** — Add TUI (`kxai-tui`), TCP IPC, actual CLI command set.
    Remove Discord/Slack bot fantasy. Replace "System Runtime" diagram with actual
    daemon↔client topology. Update REST API paths to match actual `/api/` routes.
  - **`docs/vision/roadmap.md`** — Update checkbox statuses to match reality (Phase 1 mostly done,
    Phase 2 partially). Mark completed conversational agent items.
  - **`docs/INDEX.md`** — Update architecture.yaml and interaction-model.yaml entries.
  - **`docs/glossary.md`** — Update or note entries that reference aspirational concepts
    (Agent Hierarchy, Root Coordinator, etc.).
- **Acceptance**: A new developer reading these docs understands the actual current system:
  single daemon process, TCP IPC, HTTP dashboard, CLI/TUI/GUI clients, no PostgreSQL/NATS/queues.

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
