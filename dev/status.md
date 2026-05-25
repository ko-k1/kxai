---
title: Project Status
last_updated: 2026-05-17
build_command: cargo build --workspace --exclude kxai-gui
test_command: cargo test --workspace --exclude kxai-gui
---

# Project Status

## Build
- **Status**: ✅ 0 errors
- **Env**: None required
- **Edition**: Rust 2024

| Package | Type | Build | Tests |
|---------|------|-------|-------|
| `kxai-shared` | lib | ✅ | ✅ pass |
| `kxai-core` | lib | ✅ | ✅ pass |
| `kxai-client` | lib | ✅ | ✅ pass |
| `kxai-agents` | lib | ✅ | — |
| `kxai-semantic` | lib | ✅ | — |
| `kxai-infrastructure` | lib | ✅ | ✅ 23 pass |
| `kxai-cli` | bin | ✅ | ✅ pass |
| `kxai-tui` | bin | ✅ | ✅ pass |
| `kxaid` | bin | ✅ | ✅ pass |
| `kxai-gui` | bin | ⚠️ needs GPU deps | — |

## Consumer Apps

| App | Status | Usage | Notes |
|-----|--------|-------|-------|
| **kxaid** (daemon) | ✅ working | `kxaid --port 42137 --http-port 8080` | TCP IPC + HTTP dashboard. Cancel/retry work on both paths. SSE event streaming |
| **kxai** (CLI) | ✅ working | `kxai task create -d "fix" -t src/main.rs` | Self-contained or `--connect` for daemon mode. Other commands are stubs |
| **kxai-tui** | ✅ working | `kxai-tui` | Terminal dashboard with j/k nav, cancel/retry, event log. Connects to daemon via auto-detect |
| **kxai-gui** | ⚠️ needs GPU deps | — | Needs macOS/Linux with GPU drivers for gpui |

## Architecture Overview

```
                    ┌──────────────┐
                    │   kxaid      │  ← TCP listener + optional HTTP server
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
| `crates/shared/src/protocol.rs` | Wire types for daemon IPC |
| `crates/shared/src/id.rs` | `TaskId` with `FromStr` |
| `crates/client/src/client.rs` | `DaemonClient` + `EventStream` |
| `crates/client/src/transport.rs` | Generic frame I/O |
| `apps/kxaid/src/handler.rs` | TCP dispatch + DaemonState |
| `apps/kxaid/src/http.rs` | Axum REST + SSE routes |
| `apps/kxaid/src/subscriber.rs` | SubscriberRegistry |
| `apps/kxaid/web/index.html` | SPA dashboard |
| `apps/cli/src/commands/task.rs` | `task create` with daemon path |
| `apps/tui/src/` | Ratatui TUI |
| `apps/gui/src/` | Gpui GUI |

## Known Gaps

1. **No real LLM integration in task workflow** — `MockWorkflowDriver` completes instantly (~8ms). Real LLM backends exist but not wired into batch task execution
2. **GUI needs GPU deps** — compiles on macOS/Linux with Metal/X11 but not Windows
3. **Docs partially synced** — core docs (architecture, configuration, interaction-model, roadmap, INDEX, glossary) synced. Still aspirational: `agent-model.md`, `security-model.md`, `event-system.md`, `observability.md`, `coding-restriction.md`, `future-directions.md`
4. **No rate limiting** — kxaid TCP/HTTP handlers have no request throttling
5. **Chat agent missing `run_coding_task` tool** — requires child `WorkerAgent` spawning, not yet implemented
6. **No undo system** — `/undo` command in chat not yet built
7. **Inspecting agents via CLI** — `kxai agent inspect` has no RPC on the daemon yet

## Common Commands

```bash
# Build everything except the GUI
cargo build --workspace --exclude kxai-gui

# Run daemon with HTTP dashboard
cargo run -p kxaid -- --http-port 8080

# Submit task via CLI (self-contained)
cargo run -p kxai -- task create -d "test task" -t src/main.rs

# Open TUI dashboard
cargo run -p kxai-tui

# Run all tests
cargo test --workspace --exclude kxai-gui
```
