---
title: Project Status
last_updated: 2026-09-23
build_command: cargo check --workspace --all-targets
test_command: cargo test --workspace
---

# Project Status

## Build
- **Status**: Finalize gate and ConPTY acceptance green on Windows (2026-09-23)
- **Env**: None required
- **Edition**: Rust 2024
- **Verification**: formatting, all-target check, strict Clippy, 1167 passing
  tests (442 TUI, 279 infrastructure, 137 application, 53 CLI, 45 agents,
  42 core, 29 client, 28 protocol, 24 daemon, 22 semantic, 21 shared, 10 GUI,
  and 35 in integration suites), dependency/source boundary audit, generated
  dependency graph, and 316 local Markdown links across 68 files
- **Ignored by default**: 3 Windows ConPTY `terminal_acceptance` scenarios and
  8 live `web_tools_live` tests. The ConPTY scenarios pass (2026-09-23, run
  explicitly with `--ignored --test-threads=1`)
- **Known toolchain notice**: upstream `proc-macro-error2 v2.0.1` is reported
  as future-incompatible; no workspace warning is accepted by strict Clippy

| Package | Type | All-target check | Workspace suite |
|---------|------|------------------|-----------------|
| `koteli-shared` | lib | ✅ | ✅ |
| `koteli-core` | lib | ✅ | ✅ |
| `koteli-protocol` | lib | ✅ | ✅ |
| `koteli-client` | lib | ✅ | ✅ |
| `koteli-semantic` | lib | ✅ | ✅ |
| `koteli-infrastructure` | lib | ✅ | ✅ |
| `koteli-agents` | lib | ✅ | ✅ |
| `koteli-application` | lib | ✅ | ✅ |
| `koteli-cli` | bin | ✅ | ✅ |
| `koteli` | bin | ✅ | ✅ |
| `kotelid` | bin | ✅ | ✅ |
| `koteli-gui` | bin + pure model lib | ✅ | ✅ |

## Consumer Apps

| App | Status | Usage | Notes |
|-----|--------|-------|-------|
| **kotelid** (daemon) | ✅ working | `kotelid --port 42137 --http-port 8080` | TCP IPC + HTTP dashboard; runs every chat turn (CLI and TUI) with its tools; warms the project's code index at start. The HTTP API serves only its own origin |
| **koteli** (CLI) | ✅ working | `koteli task create "fix" --targets src/main.rs` | Gateway-backed self-contained/connected tasks, chat, task/agent/status/config/trace/log/metrics, text/JSON output |
| **koteli** (TUI) | ✅ working | `koteli` | Opens on chat; turns run in the daemon and re-attach after a dropped stream. Reducer/effect input, bounded services, versioned recoverable sessions, signed-off ConPTY scenarios |
| **koteli-gui** | ✅ isolated/tested task client | `koteli-gui` | Pure reducer/model tests, active-endpoint gateway, bounded event memory, and visible failures; platform UI remains Windows-focused |

## Architecture Overview

```
                    ┌──────────────┐
                    │   kotelid      │  ← TCP listener + loopback HTTP server
                    │  (daemon)    │
                    └──────┬───────┘
                           │ TCP (length-prefixed JSON)
              ┌────────────┼──────────────┐
              ▼            ▼              ▼
        ┌──────────┐ ┌──────────┐ ┌──────────────┐
        │ koteli     │ │ koteli │ │ koteli-gui     │
        │ (CLI)    │ │ (TUI)    │ │ (GUI, gpui)  │
        └──────────┘ └──────────┘ └──────────────┘

        HTTP clients → kotelid :8080 → SPA dashboard + REST API + SSE
```

## Key Files

| File | Purpose |
|------|---------|
| `crates/protocol/src/` | Versioned daemon DTOs, typed methods, and frame codec |
| `crates/shared/src/id.rs` | `TaskId` with `FromStr` |
| `crates/application/src/agent/` | Profile/backend/repository composition and behavior routing |
| `crates/application/src/daemon/` | Daemon config/bootstrap and typed task/agent/chat/event/status services |
| `crates/application/src/daemon/chat/agent.rs` | Daemon-owned chat turns (ADR-0005) |
| `crates/application/src/daemon/chat/coding_task.rs` | `run_coding_task` delegation from chat to the task pipeline (ADR-0006) |
| `crates/application/src/code_graph/` | Code-graph service, chat tools, and worker code map (ADR-0007, ADR-0008) |
| `crates/semantic/src/` | Pure tree-sitter extraction and `CodeIndex` |
| `crates/agents/src/worker/` | Validated file-scoped `CodeWorkerAgent` behavior |
| `crates/agents/src/coordinator.rs` | Multi-file child decomposition and outcome reconciliation |
| `crates/client/src/client.rs` | Typed `DaemonClient` requests and endpoint-correct subscription entry points |
| `crates/client/src/connection.rs` | Private strict request/response framing checks |
| `crates/client/src/discovery.rs` | Project/user/default discovery and atomic endpoint records |
| `crates/client/src/subscription.rs` | `EventStream`, reconnect checkpoints, and gap recovery |
| `apps/kotelid/src/handler.rs` | TCP connection lifecycle over `DaemonApplication` |
| `apps/kotelid/src/handler/` | Typed dispatch, chat, subscription, and response adapters |
| `apps/kotelid/src/http.rs` | Axum REST + SSE routes |
| `apps/kotelid/src/server.rs` | Listener, endpoint-file, and shutdown supervision |
| `apps/kotelid/web/index.html` | SPA dashboard |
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

1. **TUI compaction estimate runs low** — the TUI decides automatic
   compaction on its own token estimate, which ran about 30% below the
   daemon's measured usage in the ConPTY fixture, so a 51% threshold fires
   near 75% of real usage
2. **Unauthenticated daemon socket** — any local process can reach the TCP
   daemon; turns are confined to the daemon's project. The HTTP API refuses
   other origins but has no authentication either
3. **No rate limiting** — kotelid TCP/HTTP handlers have no request throttling
4. **Docs partially synced** — still aspirational: `security-model.md`,
   `event-system.md`, `observability.md`, `coding-restriction.md`,
   `future-directions.md`
5. **No undo system** — `/undo` command in chat not yet built
6. **Inspecting agents via CLI** — `koteli agent inspect` has no RPC and returns
   the documented unsupported exit status

## Common Commands

```bash
# Check every workspace target
cargo check --workspace --all-targets

# Run daemon with HTTP dashboard
cargo run -p kotelid -- --http-port 8080

# Submit task via CLI (self-contained)
cargo run -p koteli-cli -- task create "test task" --targets src/main.rs

# Open TUI dashboard
cargo run -p koteli

# Run all tests
cargo test --workspace

# Lower-memory CI/development environments
CARGO_BUILD_JOBS=1 RUSTFLAGS='-C debuginfo=0' cargo test --workspace
```
