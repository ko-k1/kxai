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
- **LLM Integration**: OpenAI-compatible API (pluggable)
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

## Getting Started

*Coming soon.*
