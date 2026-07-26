---
title: Project Status
last_updated: 2026-07-26
build_command: cargo check --workspace --all-targets
test_command: cargo test --workspace
---

# Project Status

## Build
- **Status**: Phase 12 refactor compatibility release candidate passes
- **Env**: None required
- **Edition**: Rust 2024
- **Verification**: dependency/source boundary audit, formatting, all-target
  check, strict Clippy, 640 tests across 32 suites, 10 focused GUI tests,
  6 focused semantic tests, 253 focused TUI tests,
  3 explicit Windows ConPTY acceptance scenarios, persistence/recovery
  fixtures, reducer/service tests, generated dependency graph, 202+ local
  Markdown links, four Criterion benchmark groups, release binaries, and diff
  hygiene
- **Known toolchain notice**: upstream `proc-macro-error2 v2.0.1` is reported
  as future-incompatible; no workspace warning is accepted by strict Clippy

| Package | Type | All-target check | Workspace suite |
|---------|------|------------------|-----------------|
| `kxai-shared` | lib | ✅ | ✅ |
| `kxai-core` | lib | ✅ | ✅ |
| `kxai-protocol` | lib | ✅ | ✅ |
| `kxai-client` | lib | ✅ | ✅ |
| `kxai-semantic` | experimental lib | ✅ | ✅ |
| `kxai-infrastructure` | lib | ✅ | ✅ |
| `kxai-agents` | lib | ✅ | ✅ |
| `kxai-application` | lib | ✅ | ✅ |
| `kxai-cli` | bin | ✅ | ✅ |
| `kxai-tui` | bin | ✅ | ✅ |
| `kxaid` | bin | ✅ | ✅ |
| `kxai-gui` | bin + pure model lib | ✅ | ✅ |

## Consumer Apps

| App | Status | Usage | Notes |
|-----|--------|-------|-------|
| **kxaid** (daemon) | ✅ working | `kxaid --port 42137 --http-port 8080` | TCP IPC + HTTP dashboard. Cancel/retry work on both paths. SSE event streaming |
| **kxai** (CLI) | ✅ working | `kxai task create "fix" --targets src/main.rs` | Gateway-backed self-contained/connected tasks, chat, task/agent/status/config/trace/log/metrics, text/JSON output |
| **kxai-tui** | ✅ working; Phase 10 complete | `kxai-tui` | Reducer/effect input, grouped state, supervised bounded daemon/chat/shell work, render-owned caches/geometry, immutable snapshots, versioned recoverable sessions, signed-off ConPTY matrix |
| **kxai-gui** | ✅ isolated/tested task client | `kxai-gui` | Pure reducer/model tests, active-endpoint gateway, bounded event memory, and visible failures; platform UI remains Windows-focused |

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
| `crates/client/src/client.rs` | Typed `DaemonClient` requests and endpoint-correct subscription entry points |
| `crates/client/src/connection.rs` | Private strict request/response framing checks |
| `crates/client/src/discovery.rs` | Project/user/default discovery and atomic endpoint records |
| `crates/client/src/subscription.rs` | `EventStream`, reconnect checkpoints, and gap recovery |
| `apps/kxaid/src/handler.rs` | TCP connection lifecycle over `DaemonApplication` |
| `apps/kxaid/src/handler/` | Typed dispatch, chat, subscription, and response adapters |
| `apps/kxaid/src/http.rs` | Axum REST + SSE routes |
| `apps/kxaid/src/server.rs` | Listener, endpoint-file, and shutdown supervision |
| `apps/kxaid/web/index.html` | SPA dashboard |
| `apps/cli/src/lib.rs` | Parser/dispatch library and global output contract |
| `apps/cli/src/gateway.rs` | Local application and typed daemon adapters |
| `apps/cli/src/commands/task.rs` | Shared task mapping, wait/filter, and rendering use case |
| `apps/tui/src/app/state.rs` | TUI connection/task/chat/session/overlay/shell/render state ownership |
| `apps/tui/src/update/reducer.rs` | Pure TUI actions and effects |
| `apps/tui/src/daemon/service.rs` | Bounded owned daemon command/event service |
| `apps/tui/src/session/` | Versioned transactional session persistence and recovery |
| `apps/tui/src/view/chat.rs` | Render-owned pane/workspace caches and geometry |
| `apps/tui/src/shell/mod.rs` | Immutable shell render snapshots |
| `apps/gui/src/` | Gpui GUI |

## Known Gaps

1. **Docs partially synced** — core docs (architecture, configuration, interaction-model, roadmap, INDEX, glossary) synced. Still aspirational: `security-model.md`, `event-system.md`, `observability.md`, `coding-restriction.md`, `future-directions.md`
2. **No rate limiting** — kxaid TCP/HTTP handlers have no request throttling
3. **No undo system** — `/undo` command in chat not yet built
4. **Inspecting agents via CLI** — `kxai agent inspect` has no RPC and returns
   the documented unsupported exit status

## Common Commands

```bash
# Check every workspace target
cargo check --workspace --all-targets

# Run daemon with HTTP dashboard
cargo run -p kxaid -- --http-port 8080

# Submit task via CLI (self-contained)
cargo run -p kxai-cli -- task create "test task" --targets src/main.rs

# Open TUI dashboard
cargo run -p kxai-tui

# Run all tests
cargo test --workspace

# Lower-memory CI/development environments
CARGO_BUILD_JOBS=1 RUSTFLAGS='-C debuginfo=0' cargo test --workspace
```
