# kxai — AI Distributed Engineering Cluster

**AI is cognition, not infrastructure.**

kxai is a distributed runtime for AI-assisted software development. It treats AI as a reasoning engine — not the system itself — by building a deterministic, event-driven orchestration layer around LLM-powered agents.

The system is designed around a core principle: **deterministic parts belong to the system, non-deterministic parts go to AI.** Automation, scheduling, validation, dependency resolution, and state management are handled by the runtime. AI is invoked only for semantic reasoning, planning, architecture decisions, and ambiguity resolution — like an exception handler for cognition.

## Architecture Overview

```
                    ┌──────────────┐
                    │   kxaid      │  ← TCP listener (:42137) + optional HTTP server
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

- **System-first, AI-assisted** — The runtime is a deterministic state machine. AI runs on top.
- **Event-driven actor model** — Agents are stateful actors communicating via message passing over an event bus.
- **Semantic consistency** — The system reasons about meaning-level conflicts (trait changes, schema updates), not just file-line conflicts.
- **Capability security** — Every agent has scoped permissions. No agent can touch what it doesn't own.
- **Failure-premise design** — Timeouts, retries, rollbacks, and validation gates are built in from day one.

## Stack

- **Core Runtime**: Rust, Tokio, Serde
- **Agent Model**: Actor-based via Tokio channels
- **LLM Integration**: OpenAI-compatible, Anthropic/Claude, Google Gemini (pluggable, 11 provider presets, all optional — defaults to `MockBrain`)
- **Storage**: Content-addressed blob store (blake3) or in-memory

## Self-Contained

kxai is a **zero-external-dependency** application. It does not require any other services, databases, native libraries, or environment variables to build, test, and run:

| Requirement | Status |
|-------------|--------|
| Environment variables | None — `cargo build --workspace --exclude kxai-gui` works as-is |
| Native libraries | None linked — the entire workspace is pure Rust |
| External databases | None — runtime state is in-memory or on-filesystem (`.kxai/store/`) |
| External message queues | None — event bus uses in-process Tokio broadcast channels |
| External LLM APIs | Optional — `MockBrain` is the default; real providers are pluggable |
| Runtime `cargo` dependency | Optional — `CommandValidationPipeline` skips cargo checks gracefully when absent |
| Config file | Optional — `.kxai/kxai.toml` at project root, defaults if missing |
| Platform support | Cross-platform (Windows, macOS, Linux) — no `#[cfg]` platform guards |

All tests use `tempfile::TempDir` or in-memory stores. No daemon, no database, no network — `cargo test` is fully isolated.

## Documentation

| Document | Description |
|----------|-------------|
| [Vision](docs/vision/vision.md) | Core philosophy and design principles |
| [Architecture](docs/architecture/architecture.md) | System structure and layer boundaries |
| [Agent Model](docs/agents/agent-model.md) | Agent lifecycle, capabilities, communication |
| [Event System](docs/core/event-system.md) | Event types, bus, sourcing |
| [MCP Architecture](docs/mcp/architecture.md) | Protocol layer: tools, resources, sampling, distributed node model |
| [Task System](docs/core/task-system.md) | Task model, state machine, dependency graph |
| [Memory Model](docs/agents/memory-model.md) | Multi-layer memory hierarchy |
| [Consistency Model](docs/core/consistency-model.md) | Semantic consistency, locking, transactions |
| [Workflow](docs/core/workflow.md) | End-to-end execution flow |
| [Repository Model](docs/core/repository-model.md) | Source control abstraction |
| [Roadmap](docs/vision/roadmap.md) | Implementation phases and milestones |
| [Configuration](docs/architecture/configuration.md) | Config file, env vars, CLI flags, validation |
| [Error Handling](docs/quality/error-handling.md) | Error type hierarchy, propagation, recovery strategies |
| [Glossary](docs/glossary.md) | Complete terminology reference |
| [Model Router](docs/operations/model-router.md) | Cost-aware model selection and escalation |
| [Scheduler](docs/core/scheduler.md) | Task graph processing, resource allocation |
| [Security Model](docs/core/security-model.md) | Capability security, isolation, prompt injection prevention |
| [Failure Mode](docs/quality/failure-mode.md) | Failure catalog, detection, recovery |
| [Observability](docs/operations/observability.md) | Tracing, metrics, reasoning log |
| [Semantic Indexing](docs/operations/semantic-indexing.md) | Code understanding (tree-sitter, symbol graph) |
| [Knowledge Compression](docs/operations/knowledge-compression.md) | Context reduction for AI invocations |
| [Testing Strategy](docs/quality/testing-strategy.md) | Mock-first, multi-level testing |
| [Interaction Model](docs/agents/interaction-model.md) | CLI, Discord bot, web dashboard, API |
| [Project Structure](docs/architecture/project-structure.md) | Crate layout and dependency rules |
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

# Run the daemon with HTTP dashboard
cargo run -p kxaid -- --http-port 8080

# Submit a task via CLI (self-contained mode)
cargo run -p kxai -- task create -d "test task" -t src/main.rs

# Open terminal dashboard
cargo run -p kxai-tui
```

All state is kept at the project root: `.kxai/kxai.toml` (config), `.kxai/daemon.json` (port file), `.kxai/store/` (content-addressed blob data).
