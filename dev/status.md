---
title: Project Status
last_updated: 2026-07-25
build_command: cargo check --workspace --all-targets
test_command: cargo test --workspace
---

# Project Status

## Build
- **Status**: ✅ Phase 6 global gate passes
- **Env**: None required
- **Edition**: Rust 2024
- **Verification**: dependency/source boundary audit, formatting, all-target
  check, strict Clippy, 488 tests across 22 suites, separate `kxai-gui` check,
  and diff hygiene
- **Known toolchain notice**: upstream `proc-macro-error2 v2.0.1` is reported
  as future-incompatible; no workspace warning is accepted by strict Clippy

| Package | Type | All-target check | Workspace suite |
|---------|------|------------------|-----------------|
| `kxai-shared` | lib | ✅ | ✅ |
| `kxai-core` | lib | ✅ | ✅ |
| `kxai-protocol` | lib | ✅ | ✅ |
| `kxai-client` | lib | ✅ | ✅ |
| `kxai-infrastructure` | lib | ✅ | ✅ |
| `kxai-agents` | lib | ✅ | ✅ |
| `kxai-application` | lib | ✅ | ✅ |
| `kxai-cli` | bin | ✅ | ✅ |
| `kxai-tui` | bin | ✅ | ✅ |
| `kxaid` | bin | ✅ | ✅ |
| `kxai-gui` | bin | ✅ | ✅ compile gate |

## Consumer Apps

| App | Status | Usage | Notes |
|-----|--------|-------|-------|
| **kxaid** (daemon) | ✅ working | `kxaid --port 42137 --http-port 8080` | TCP IPC + HTTP dashboard. Cancel/retry work on both paths. SSE event streaming |
| **kxai** (CLI) | ✅ working | `kxai task create -d "fix" -t src/main.rs` | Self-contained or `--connect` for daemon mode. Other commands are stubs |
| **kxai-tui** | ✅ working | `kxai-tui` | Terminal dashboard with j/k nav, cancel/retry, event log. Connects to daemon via auto-detect |
| **kxai-gui** | 🟡 compile-only gate | `kxai-gui` | Compiles on the current Windows toolchain; behavior isolation and meaningful tests remain Phase 11 work |

## Architecture Overview

```
                    ┌──────────────┐
                    │   kxaid      │  ← TCP listener + loopback HTTP server
                    │  (daemon)    │
                    └──────┬───────┘
                           │ TCP (length-prefixed JSON)
              ┌────────────┼──────────────┐
              ▼            ▼              ▼
        ┌──────────┐ ┌──────────┐ ┌──────────────┐
        │ kxai     │ │ kxai-tui │ │ kxai-gui     │
        │ (CLI)    │ │ (TUI)    │ │ (GUI, gpui)  │
        └──────────┘ └──────────┘ └──────────────┘

        HTTP clients → kxaid :8080 → SPA dashboard + REST API + SSE
```

## Key Files

| File | Purpose |
|------|---------|
| `crates/protocol/src/` | Versioned daemon DTOs, typed methods, and frame codec |
| `crates/shared/src/id.rs` | `TaskId` with `FromStr` |
| `crates/application/src/agent/` | Profile/backend/repository composition and behavior routing |
| `crates/application/src/daemon/` | Daemon config/bootstrap and typed task/agent/chat/event/status services |
| `crates/agents/src/worker/` | Validated file-scoped `CodeWorkerAgent` behavior |
| `crates/agents/src/coordinator.rs` | Multi-file child decomposition and outcome reconciliation |
| `crates/client/src/client.rs` | `DaemonClient` + `EventStream` |
| `crates/client/src/transport.rs` | Generic frame I/O |
| `apps/kxaid/src/handler.rs` | TCP connection lifecycle over `DaemonApplication` |
| `apps/kxaid/src/handler/` | Typed dispatch, chat, subscription, and response adapters |
| `apps/kxaid/src/http.rs` | Axum REST + SSE routes |
| `apps/kxaid/src/server.rs` | Listener, endpoint-file, and shutdown supervision |
| `apps/kxaid/web/index.html` | SPA dashboard |
| `apps/cli/src/commands/task.rs` | `task create` with daemon path |
| `apps/tui/src/` | Ratatui TUI |
| `apps/gui/src/` | Gpui GUI |

## Known Gaps

1. **GUI tests/behavior isolation pending** — compile gate passes; Phase 11
   reducer/gateway coverage remains open
2. **Docs partially synced** — core docs (architecture, configuration, interaction-model, roadmap, INDEX, glossary) synced. Still aspirational: `security-model.md`, `event-system.md`, `observability.md`, `coding-restriction.md`, `future-directions.md`
3. **No rate limiting** — kxaid TCP/HTTP handlers have no request throttling
4. **Chat agent child-task submission incomplete** — the task pipeline uses
   `CodeWorkerAgent`, but every interactive UI does not yet wire
   `run_agent_task`
5. **No undo system** — `/undo` command in chat not yet built
6. **Inspecting agents via CLI** — `kxai agent inspect` has no RPC on the daemon yet

## Common Commands

```bash
# Check every workspace target
cargo check --workspace --all-targets

# Run daemon with HTTP dashboard
cargo run -p kxaid -- --http-port 8080

# Submit task via CLI (self-contained)
cargo run -p kxai -- task create -d "test task" -t src/main.rs

# Open TUI dashboard
cargo run -p kxai-tui

# Run all tests
cargo test --workspace

# Lower-memory CI/development environments
CARGO_BUILD_JOBS=1 RUSTFLAGS='-C debuginfo=0' cargo test --workspace
```
