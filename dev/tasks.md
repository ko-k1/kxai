---
title: Project Tasks
last_updated: 2026-05-16
---

# Project Tasks

## Active

### T-001: Wire SubscriberRegistry to EventBus
- **Status**: blocked (needs event forwarding path) | **Priority**: high | **Area**: daemon
- **Depends on**: —
- **Desc**: `SubscriberRegistry::fan_out()` was removed during dead code cleanup.
  TCP event subscribers still exist in the protocol but receive zero events.
  Wire the registry into the daemon's event publication path.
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
- **Status**: ✅ done | **Priority**: low | **Area**: all
- **Desc**: All 14+ compiler warnings fixed. Removed `send_event`, `fan_out`,
  `JsonOutput`, `print_json`, `print_key_value`, `SummaryBuilder`, `running_count`,
  unused config fields, unused imports. `Mode::Submit` kept with `#[allow(dead_code)]`.
  `cmd_tx` param prefixed with `_`.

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
- **Status**: partial | **Priority**: low | **Area**: docs
- **Desc**: `docs/project-structure.md` updated to match current layout.
  `docs/architecture.md`, `docs/interaction-model.md`, `docs/configuration.md`,
  and `docs/roadmap.md` still describe a planned system (NATS, PostgreSQL, multi-process)
  that differs from actual daemon+TCP+client architecture.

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
- **Status**: pending | **Priority**: medium | **Area**: all
- **Depends on**: T-015
- **Desc**: Full flow: snapshot → apply changes → commit → rollback → verify files match original.
  Test capability deny, atomic-write crash safety, rollback correctness.
- **Acceptance**: `cargo test --workspace` green. Full end-to-end sandbox test passes.

### T-017: Project isolation — remove build gates, dead crates, external deps at runtime
- **Status**: ✅ done | **Priority**: high | **Area**: all
- **Desc**: Removed `KXAI_LIB_SEARCH_PATH` build gate (`crates/shared/build.rs`),
  removed `kxai-semantic` from workspace members, config file moved to
  `kxai.toml` at project root (daemon + CLI), `CommandValidationPipeline`
  gracefully degrades when `cargo` is not on `$PATH`.
- **Acceptance**: `cargo build --workspace --exclude kxai-gui` succeeds without
  any env vars. `cargo test --workspace --exclude kxai-gui` passes.
  Daemon reads `kxai.toml` from project root. CLI merges `kxai.toml` with CLI args.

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
