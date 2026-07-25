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
- **Capability security** — Agent-facing tools and repository operations use scoped application permissions; process execution is not an OS sandbox.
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

kxai can run **offline without an external service** when the mock provider and
in-memory repository are selected. Remote providers require their network
endpoint and credentials; authorized command tools also rely on host
executables such as Cargo, Git, or rustc.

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
| [Phase 3 Package Migration](docs/migrations/phase-3-package-skeleton.md) | New protocol/application crates and changed Rust paths |
| [Phase 4 Protocol Migration](docs/migrations/phase-4-protocol-decomposition.md) | Versioned envelopes, DTO paths, privacy breaks, and compatibility |
| [Phase 5 Infrastructure Migration](docs/migrations/phase-5-infrastructure-adapters.md) | Adapter paths, production type renames, resource limits, and validation semantics |
| [Phase 6 Agent Migration](docs/migrations/phase-6-agent-behaviors.md) | Code-worker construction, application composition, coordinator lifecycle, and removed Rust APIs |
| [Phase 7 Daemon Migration](docs/migrations/phase-7-daemon-application.md) | Application services, cursor/gap subscriptions, config defaults, and owned shutdown |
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
cargo run -p kxai

# Or explicitly:
cargo run -p kxai -- chat

# Submit a task via CLI (power users / scripting)
cargo run -p kxai -- task create "test task" --targets src/main.rs

# Open terminal dashboard with task list, chat, and node graph
cargo run -p kxai-tui
```

All state is kept at the project root: `.kxai/kxai.toml` (config), `.kxai/daemon.json` (port file), `.kxai/store/` (content-addressed blob data).

## Quick Start: Your First Chat

```bash
cargo run -p kxai
# → opens interactive chat with the mock provider by default.
# → pass --provider or configure .kxai/kxai.toml for a real LLM.
```
