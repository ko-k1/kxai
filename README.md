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
| [Vision](docs/vision/vision.md) | Core philosophy and design principles |
| [Architecture](docs/architecture/architecture.md) | System structure and layer boundaries |
| [Agent Model](docs/agents/agent-model.md) | Agent lifecycle, capabilities, communication |
| [Event System](docs/core/event-system.md) | Event types, bus, sourcing |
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
| [Future Directions](docs/vision/future-directions.md) | Self-improving scheduler, negotiation protocol, CRDT, recursive agents |

### Architecture Decision Records (ADR)

| Document | Description |
|----------|-------------|
| [ADR-0001](docs/adr/0001-event-driven-runtime.md) | Event-driven architecture |
| [ADR-0002](docs/adr/0002-actor-model.md) | Actor model for agents |
| [ADR-0003](docs/adr/0003-semantic-locking.md) | Semantic locking over file-level locking |

## Getting Started

`KXAI_LIB_SEARCH_PATH` must be set to a valid native library search path before building the workspace. The build script validates this variable and fails fast with a clear message if it is missing or empty.

*Coming soon.*
