---
title: Project Status
last_updated: 2026-05-16
build_command: KXAI_LIB_SEARCH_PATH=/usr/lib cargo build -p kxai-shared -p kxai-core -p kxai-client -p kxai-cli -p kxai-tui -p kxaid
test_command: KXAI_LIB_SEARCH_PATH=/usr/lib cargo test -p kxai-shared -p kxai-core -p kxai-client -p kxai-cli -p kxai-tui -p kxaid
---

# Project Status

## Build
- **Status**: ✅ 0 errors
- **Env**: `KXAI_LIB_SEARCH_PATH=/usr/lib` required (checked by build.rs)
- **Edition**: Rust 2024

| Package | Type | Build | Tests |
|---------|------|-------|-------|
| `kxai-shared` | lib | ✅ | ✅ pass |
| `kxai-core` | lib | ✅ | ✅ pass |
| `kxai-client` | lib | ✅ | ✅ pass |
| `kxai-agents` | lib | ✅ | — |
| `kxai-infrastructure` | lib | ✅ | — |
| `kxai-cli` | bin | ✅ | ✅ pass |
| `kxai-tui` | bin | ✅ | ✅ pass |
| `kxaid` | bin | ✅ | ✅ pass |
| `kxai-gui` | bin | ✅ (needs GPU deps) | — |

## Consumer Apps

| App | Status | Usage | Notes |
|-----|--------|-------|-------|
| **kxaid** (daemon) | ✅ working | `kxaid --port 42137 --http-port 8080` | TCP IPC + HTTP dashboard. Both cancel/retry work via HTTP; TCP handlers are stubs |
| **kxai** (CLI) | ✅ working | `kxai task create -d "fix" -t src/main.rs` | Self-contained or `--connect` for daemon mode. Other commands are stubs |
| **kxai-tui** | ✅ working | `kxai-tui` | Terminal dashboard with j/k nav, cancel/retry, event log. Connects to daemon via auto-detect |
| **kxai-gui** | ❌ blocked | — | Needs macOS/Linux with GPU drivers for gpui |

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

1. **SubscriberRegistry not wired** — `fan_out()` removed, TCP subscribers get no events
2. **TCP cancel/retry are stubs** — HTTP versions work, TCP handlers echo IDs
3. **No real LLM integration** — MockBrain completes instantly (~8ms)
4. **CLI has 4 stub commands** — `trace`, `config`, `agent`, partial `status`
5. **Scheduler only tracks queued tasks** — no API for running/completed
6. **GUI needs GPU deps** — compiles on macOS/Linux with Metal/X11 but not Windows
7. **Docs partially synced** — `project-structure.md` updated; `architecture.md` still aspirational
8. **No rate limiting** — kxaid TCP/HTTP handlers have no request throttling
9. **Unbounded channel risk** — `SubscriberRegistry::register()` switched to bounded (cap 1024)

## Common Commands

```bash
# Build everything except GUI
KXAI_LIB_SEARCH_PATH=/usr/lib cargo build -p kxai-shared -p kxai-core -p kxai-client -p kxai-cli -p kxai-tui -p kxaid

# Run daemon with HTTP dashboard
KXAI_LIB_SEARCH_PATH=/usr/lib cargo run -p kxaid -- --http-port 8080

# Submit task via CLI (self-contained)
KXAI_LIB_SEARCH_PATH=/usr/lib cargo run -p kxai -- task create -d "test task" -t src/main.rs

# Open TUI dashboard
KXAI_LIB_SEARCH_PATH=/usr/lib cargo run -p kxai-tui

# Run all tests
KXAI_LIB_SEARCH_PATH=/usr/lib cargo test -p kxai-shared -p kxai-core -p kxai-client -p kxai-cli -p kxai-tui -p kxaid
```
