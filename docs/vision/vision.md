---
title: Vision
tags: [philosophy, core, design-principle]
related: [../architecture/architecture.md, ../core/workflow.md, ../vision/roadmap.md]
glossary: [AI as cognition, system-first, deterministic core, exception-handler pattern]
priority: required
reading_order: 1
---

# Vision

## Core Principle

**AI is cognition, not infrastructure.**

kxai is built on a single design principle: **AI should never be the system itself — it should be the reasoning engine that the system invokes when deterministic logic is insufficient.**

Most AI coding tools operate as "LLM wrapper + git apply." This treats AI as the entire application, leading to high cost, high latency, non-deterministic behavior, context bloat, and state management failures at scale.

kxai takes the opposite approach.

## System Responsibility (Deterministic)

The runtime handles everything that can be automated:

- Orchestration and workflow execution
- Task scheduling and dependency resolution
- Event routing and message passing
- Source control abstraction (snapshot, commit, rollback)
- Validation pipeline (AST check, typecheck, lint, security policy)
- Caching and indexing
- Retry and failure recovery
- Lock and consistency management
- Token and resource budgeting

## AI Responsibility (Non-Deterministic)

AI is invoked only for semantic reasoning:

- Architecture design and tradeoff analysis
- Code generation and refactoring reasoning
- Semantic review and ambiguity resolution
- Planning and intent understanding
- Naming and abstraction decisions
- Root cause analysis on failure

## The Exception-Handler Pattern

AI invocation should follow the same pattern as exception handling in programming languages:

```
normal flow → system pipeline (deterministic)
on ambiguity/failure → invoke AI (semantic reasoning)
```

This means the system runs autonomously the vast majority of the time. AI is called only when the deterministic pipeline hits an edge case, a semantic conflict, an unresolved dependency, or a decision that requires understanding intent.

## Design Philosophy

- **System-first, AI-assisted** — The runtime is a deterministic state machine. AI operates on top of it.
- **Deterministic core** — The core workflow engine, scheduler, and validation pipeline must be fully deterministic and testable.
- **AI as pluggable engine** — The LLM backend is a replaceable component behind a `SamplingBackend` trait (MCP sampling protocol). Mock first, integrate later.
- **Cost awareness** — Every AI invocation has a cost (tokens, latency, compute). The system should use cheap models first and escalate to expensive models only when needed.
- **Observability by default** — All AI actions are recorded in an append-only reasoning log. Every decision is traceable, replayable, and auditable.

## Non-Goals

- Fully autonomous AGI-level development
- Replacing human architects and decision-makers
- Fully shared mutable memory between agents
- Unrestricted agent permissions
- Real-time synchronous AI invocation (AI should never block the pipeline)
- Replacing existing developer tools (kxai orchestrates them)

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | Implements this vision as a concrete system structure |
| [Workflow](../core/workflow.md) | Realizes the "AI as exception handler" pattern |
| [Roadmap](../vision/roadmap.md) | Phased plan to build toward this vision |
| [Glossary](glossary.md) | Terminology used throughout this document |
| [ADR-0001](adr/0001-event-driven-runtime.md) | Architecture decision: event-driven over RPC |
| [ADR-0002](adr/0002-actor-model.md) | Architecture decision: actor model for agents |
