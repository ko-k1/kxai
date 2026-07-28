# kxai — AI Orchestration Cluster

**AI is cognition, not infrastructure.**

kxai is an AI orchestration platform — a single-process runtime where you **talk to AI naturally** through chat, and AI can decompose your intent into orchestrated agent tasks behind the scenes. Agent activity is emitted as graph events and can be inspected in the TUI node graph; web/GUI graph renderers remain planned work.

The system is built on a core principle: **deterministic parts belong to the system, non-deterministic parts go to AI.** Automation, scheduling, state management, and event routing are handled by the runtime. AI drives semantic reasoning, planning, research, code generation, analysis, and creative work — any knowledge task, not just software development.

## Architecture Overview

```
                    ┌──────────────┐
                    │   kxaid      │  ← TCP listener (:42137) + loopback HTTP server
                    │  (daemon)    │
                    └──────┬───────┘
                           │ TCP (length-prefixed JSON frames)
              ┌────────────┼──────────────┐
              ▼            ▼              ▼
        ┌──────────┐ ┌──────────┐ ┌──────────────┐
        │ kxai     │ │ kxai-tui │ │ kxai-gui     │
        │ (CLI)    │ │ (TUI)    │ │ (GUI, gpui)  │
        └──────────┘ └──────────┘ └──────────────┘

        HTTP clients → kxaid :42138 → SPA dashboard + REST API + SSE event stream
```

## Design Pillars

- **Chat-first, task-internal** — You talk to AI naturally. Tasks are internal: AI decomposes intent into agent work.
- **System-first, AI-assisted** — The runtime is a deterministic state machine. AI runs on top.
- **Event-driven actor model** — Agents are stateful actors communicating via message passing over an event bus.
- **Live orchestration visualization** — Agent node events expose thinking, tool calls, and output. The TUI renders these as a live graph; browser and GUI graph views are future work.
- **Any knowledge work** — Not just code. Research, OSINT, writing, analysis, design — any task AI can help with.
- **Capability security** — Agent-facing paths are filtered by a Git-compatible
  `.agentignore` boundary; commands operate on transactional materializations,
  with confirmation for unknown/escaping behavior and optional OCI isolation.
- **Failure-premise design** — Timeouts, retries, rollbacks, and validation gates are built in from day one.

## Stack

- **Core Runtime**: Rust, Tokio, Serde
- **Agent Model**: Actor-based via Tokio channels
- **Package boundaries**: provider-neutral ports in `kxai-core`, daemon framing
  in `kxai-protocol`, concrete adapters in `kxai-infrastructure`, and
  cross-layer composition in `kxai-application`
- **LLM Integration**: OpenAI-compatible, Anthropic/Claude, Google Gemini, OpenCode Zen, and other presets (pluggable and optional — the `mock` selector uses deterministic `OfflineBackend`)
- **Storage**: Content-addressed blob store (blake3) or in-memory

## Self-Contained

kxai can run **offline without an external service** with the mock provider.
The real project is the default repository; volatile in-memory mode is
explicit. Remote providers require their network endpoint and credentials.
Shell-enabled profiles default to a transactional host materialization:
known project commands run directly, while unknown or escaping commands require
confirmation. Docker or Podman remains an optional hardened mode.

| Requirement | Status |
|-------------|--------|
| Environment variables | None — `cargo build --workspace --exclude kxai-gui` works as-is |
| Native libraries | None linked — the entire workspace is pure Rust |
| External databases | None — runtime state is in-memory or on-filesystem (`.kxai/store/`) |
| External message queues | None — event bus uses in-process Tokio broadcast channels |
| External LLM APIs | Optional in mock mode; real providers are pluggable |
| Runtime `cargo` dependency | Required for enabled hard Cargo validation checks on a filesystem repository |
| Config file | Optional for offline defaults; provider/profile settings use `.kxai/kxai.toml` and `.kxai/agents.toml` |
| Platform support | Core/CLI/TUI are cross-platform; the current GUI path is Windows-focused |

All tests use `tempfile::TempDir` or in-memory stores. No daemon, no database, no network — `cargo test` is fully isolated.

## Documentation

| Document | Description |
|----------|-------------|
| [Vision](docs/vision/vision.md) | Core philosophy and design principles |
| [Architecture](docs/architecture/architecture.md) | System structure and layer boundaries |
| [Agent Model](docs/agents/agent-model.md) | Agent lifecycle, capabilities, communication |
| [Event System](docs/core/event-system.md) | Event types, bus, sourcing |
| [MCP Architecture](docs/mcp/architecture.md) | Future protocol layer for MCP tools, resources, sampling, and distributed nodes |
| [Task System](docs/core/task-system.md) | Task model, state machine, dependency graph |
| [Memory Model](docs/agents/memory-model.md) | Multi-layer memory hierarchy |
| [Consistency Model](docs/core/consistency-model.md) | Semantic consistency, locking, transactions |
| [Workflow](docs/core/workflow.md) | End-to-end execution flow |
| [Repository Model](docs/core/repository-model.md) | Source control abstraction |
| [Roadmap](docs/vision/roadmap.md) | Implementation phases and milestones |
| [Configuration](docs/architecture/configuration.md) | Config file, env vars, CLI flags, validation |
| [Error Handling](docs/quality/error-handling.md) | Error type hierarchy, propagation, recovery strategies |
| [Glossary](docs/glossary.md) | Complete terminology reference |
| [Node Graph](docs/operations/node-graph.md) | Live agent orchestration visualization |
| [Model Router](docs/operations/model-router.md) | Planned cost-aware model selection and escalation |
| [Scheduler](docs/core/scheduler.md) | Task graph processing, resource allocation |
| [Security Model](docs/core/security-model.md) | Capability security, isolation, prompt injection prevention |
| [Failure Mode](docs/quality/failure-mode.md) | Failure catalog, detection, recovery |
| [Observability](docs/operations/observability.md) | Tracing, metrics, reasoning log |
| [Semantic Indexing](docs/operations/semantic-indexing.md) | Code understanding (tree-sitter, symbol graph) |
| [Knowledge Compression](docs/operations/knowledge-compression.md) | Context reduction for AI invocations |
| [Smart Compaction](docs/architecture/smart-compaction.md) | Chat `/compact` behavior and planned smart-compaction pipeline |
| [Testing Strategy](docs/quality/testing-strategy.md) | Mock-first, multi-level testing |
| [Interaction Model](docs/agents/interaction-model.md) | CLI, TUI, GUI, web dashboard, TCP/HTTP API |
| [Project Structure](docs/architecture/project-structure.md) | Crate layout and dependency rules |
| [Generated Dependency Graph](docs/generated/crate-dependencies.md) | Current direct workspace dependencies from `cargo metadata` |
| [Phase 0/12 Release Evidence](docs/quality/phase-12-performance-baseline.md) | Baseline/current benchmarks, binaries, memory, coverage, and reproduction |
| [Phase 3 Package Migration](docs/migrations/phase-3-package-skeleton.md) | New protocol/application crates and changed Rust paths |
| [Phase 4 Protocol Migration](docs/migrations/phase-4-protocol-decomposition.md) | Versioned envelopes, DTO paths, privacy breaks, and compatibility |
| [Phase 5 Infrastructure Migration](docs/migrations/phase-5-infrastructure-adapters.md) | Adapter paths, production type renames, resource limits, and validation semantics |
| [Phase 6 Agent Migration](docs/migrations/phase-6-agent-behaviors.md) | Code-worker construction, application composition, coordinator lifecycle, and removed Rust APIs |
| [Phase 7 Daemon Migration](docs/migrations/phase-7-daemon-application.md) | Application services, cursor/gap subscriptions, config defaults, and owned shutdown |
| [Phase 8 Client Migration](docs/migrations/phase-8-typed-client-discovery.md) | Complete daemon endpoints, strict protocol errors, discovery order, and reconnect/resync |
| [Phase 9 CLI Migration](docs/migrations/phase-9-cli-adapters.md) | Gateway ownership, shared task flow, output contracts, and stable exits |
| [Phase 10 TUI Migration](docs/migrations/phase-10-tui-state-persistence.md) | Reducer/services, bounded delivery, transactional sessions, and terminal verification |
| [Phase 11 GUI/Semantic Migration](docs/migrations/phase-11-gui-semantic-quarantine.md) | Pure GUI behavior, active-client gateway, bounded event memory, and explicit semantic unsupported contracts |
| [0.1.0 Compatibility Migration](docs/migrations/phase-12-compatibility-release.md) | Consolidated Rust API, runtime, validation, protocol, endpoint, config, and session migration |
| [Self-Contained](docs/operations/self-contained.md) | Zero-external-dependency design, build/runtime/platform isolation |
| [Future Directions](docs/vision/future-directions.md) | Self-improving scheduler, negotiation protocol, CRDT, recursive agents |

### Architecture Decision Records (ADR)

| Document | Description |
|----------|-------------|
| [ADR-0001](docs/adr/0001-event-driven-runtime.md) | Event-driven architecture |
| [ADR-0002](docs/adr/0002-actor-model.md) | Actor model for agents |
| [ADR-0003](docs/adr/0003-semantic-locking.md) | Semantic locking over file-level locking |

## Getting Started

```bash
# Build everything except the GUI
cargo build --workspace --exclude kxai-gui

# Run the daemon; HTTP is always on loopback (override its default port here)
cargo run -p kxaid -- --http-port 8080

# Start a chat session (default entry point)
cargo run -p kxai-cli

# Or explicitly:
cargo run -p kxai-cli -- chat

# Submit a task via CLI (power users / scripting)
cargo run -p kxai-cli -- task create "test task" --targets src/main.rs

# Submit to an already configured daemon
cargo run -p kxai-cli -- task create "test task" --targets src/main.rs --connect

# Machine-readable status/config/results (trace and log use NDJSON)
cargo run -p kxai-cli -- --output json status

# Open terminal dashboard with task list, chat, and node graph
cargo run -p kxai-tui
```

Project state is kept under `.kxai/`: `kxai.toml` is configuration,
`daemon.json` is the atomically replaced daemon endpoint record, and `store/`
contains content-addressed repository data. A user-wide endpoint record may
also be published so clients outside the project can discover the daemon; see
[Self-Contained](docs/operations/self-contained.md#state).

CLI exit statuses are stable: `0` success, `1` internal failure, `2` invalid
input, `3` unavailable daemon/stream, `4` unsupported operation, and `5`
operation/task failure. Interactive `chat` and `start` commands support text
output only. See the [Phase 9 CLI migration
guide](docs/migrations/phase-9-cli-adapters.md) for scripting and compatibility
details.

The TUI now uses grouped state, reducer/effect input, supervised bounded
daemon/shell services, and a versioned recoverable session store. Existing
sessions migrate automatically; back up `.kxai/session/` before downgrading.
See the [Phase 10 TUI state and persistence migration
guide](docs/migrations/phase-10-tui-state-persistence.md).

The Windows-focused GUI now isolates pure reducer/model behavior from GPUI and
reuses its active complete daemon endpoint for every task operation. The
experimental semantic crate is workspace-tested but cannot report placeholder
analysis success or be consumed by production packages. See the
[Phase 11 GUI and semantic migration
guide](docs/migrations/phase-11-gui-semantic-quarantine.md).

## Quick Start: Your First Chat

```bash
cargo run -p kxai-cli
# → opens interactive chat with the mock provider by default.
# → pass --provider or configure .kxai/kxai.toml for a real LLM.
```
