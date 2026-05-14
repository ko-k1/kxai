# kxai — AI Distributed Engineering Cluster

**AI is cognition, not infrastructure.**

kxai is a distributed runtime for AI-assisted software development. It treats AI as a reasoning engine — not the system itself — by building a deterministic, event-driven orchestration layer around LLM-powered agents.

The system is designed around a core principle: **deterministic parts belong to the system, non-deterministic parts go to AI.** Automation, scheduling, validation, dependency resolution, and state management are handled by the runtime. AI is invoked only for semantic reasoning, planning, architecture decisions, and ambiguity resolution — like an exception handler for cognition.

## Architecture Overview

```
                ┌──────────────┐
                │ Root Agent   │
                └──────┬───────┘
                       │
          ┌────────────┼────────────┐
          ▼            ▼            ▼
    Backend Lead  Frontend Lead  Infra Lead
          │
     Event Bus
          │
   ┌──────┼──────┐
   ▼      ▼      ▼
 Worker  Worker  Worker
```

## Design Pillars

- **System-first, AI-assisted** — The runtime is a deterministic state machine. AI runs on top.
- **Event-driven actor model** — Agents are stateful actors communicating via message passing over an event bus.
- **Semantic consistency** — The system reasons about meaning-level conflicts (trait changes, schema updates), not just file-line conflicts.
- **Capability security** — Every agent has scoped permissions. No agent can touch what it doesn't own.
- **Failure-premise design** — Timeouts, retries, rollbacks, and validation gates are built in from day one.

## Stack

- **Core Runtime**: Rust, Tokio, Serde, sqlx
- **Agent Model**: Actor-based via Tokio channels or NATS
- **Source Abstraction**: gitoxide / libgit2
- **Semantic Analysis**: tree-sitter
- **LLM Integration**: OpenAI-compatible, Anthropic/Claude, Google Gemini (pluggable, 11 provider presets)
- **Storage**: SQLite (dev) → PostgreSQL (production)

## Documentation

| Document | Description |
|----------|-------------|
| [Vision](docs/vision.md) | Core philosophy and design principles |
| [Architecture](docs/architecture.md) | System structure and layer boundaries |
| [Agent Model](docs/agent-model.md) | Agent lifecycle, capabilities, communication |
| [Event System](docs/event-system.md) | Event types, bus, sourcing |
| [Task System](docs/task-system.md) | Task model, state machine, dependency graph |
| [Memory Model](docs/memory-model.md) | Multi-layer memory hierarchy |
| [Consistency Model](docs/consistency-model.md) | Semantic consistency, locking, transactions |
| [Workflow](docs/workflow.md) | End-to-end execution flow |
| [Repository Model](docs/repository-model.md) | Source control abstraction |
| [Roadmap](docs/roadmap.md) | Implementation phases and milestones |
| [Configuration](docs/configuration.md) | Config file, env vars, CLI flags, validation |
| [Error Handling](docs/error-handling.md) | Error type hierarchy, propagation, recovery strategies |
| [Glossary](docs/glossary.md) | Complete terminology reference |
| [Model Router](docs/model-router.md) | Cost-aware model selection and escalation |
| [Scheduler](docs/scheduler.md) | Task graph processing, resource allocation |
| [Security Model](docs/security-model.md) | Capability security, isolation, prompt injection prevention |
| [Failure Mode](docs/failure-mode.md) | Failure catalog, detection, recovery |
| [Observability](docs/observability.md) | Tracing, metrics, reasoning log |
| [Semantic Indexing](docs/semantic-indexing.md) | Code understanding (tree-sitter, symbol graph) |
| [Knowledge Compression](docs/knowledge-compression.md) | Context reduction for AI invocations |
| [Testing Strategy](docs/testing-strategy.md) | Mock-first, multi-level testing |
| [Interaction Model](docs/interaction-model.md) | CLI, Discord bot, web dashboard, API |
| [Project Structure](docs/project-structure.md) | Crate layout and dependency rules |
| [Future Directions](docs/future-directions.md) | Self-improving scheduler, negotiation protocol, CRDT, recursive agents |

### Architecture Decision Records (ADR)

| Document | Description |
|----------|-------------|
| [ADR-0001](docs/adr/0001-event-driven-runtime.md) | Event-driven architecture |
| [ADR-0002](docs/adr/0002-actor-model.md) | Actor model for agents |
| [ADR-0003](docs/adr/0003-semantic-locking.md) | Semantic locking over file-level locking |

## Getting Started

`KXAI_LIB_SEARCH_PATH` must be set to a valid native library search path before building the workspace. The build script validates this variable and fails fast with a clear message if it is missing or empty.

*Coming soon.*
