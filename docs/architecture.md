# Architecture

## High-Level Structure

kxai is a three-layer hierarchical system with peer-to-peer communication between sibling agents.

```
                ┌──────────────────────────────────────────┐
                │           Root Coordinator               │
                │  planning · memory · task queue · spawn  │
                └────────────────┬─────────────────────────┘
                                 │
                 ┌───────────────┼───────────────┐
                 ▼               ▼               ▼
        ┌────────────────┐ ┌──────────┐ ┌────────────────┐
        │  Backend Lead  │ │Frontend  │ │   Infra Lead   │
        │  domain memory │ │ Lead     │ │  domain memory │
        │  capability    │ │          │ │  capability    │
        └───────┬────────┘ └────┬─────┘ └───────┬────────┘
                │               │                │
           ┌────┼────┐         │            ┌───┼───┐
           ▼    ▼    ▼         ▼            ▼   ▼   ▼
        ┌──┐ ┌──┐ ┌──┐     ┌──┐          ┌──┐ ┌──┐ ┌──┐
        │API│ │DB│ │Cch│    │UI│          │Dpl│ │Mon│ │  │
        └──┘ └──┘ └──┘     └──┘          └──┘ └──┘ └──┘
               │
          Event Bus
               │
   ┌───────────┼───────────┐
   ▼           ▼           ▼
 Worker      Worker      Worker
(ephemeral) (ephemeral) (ephemeral)
```

## Layer Breakdown

### Core Runtime (Kernel)

The runtime is the deterministic heart of the system. It has no AI dependency.

| Component | Responsibility |
|-----------|---------------|
| Agent Runtime | Actor lifecycle, mailbox, state management |
| Task System | Task creation, state machine, dependency graph |
| Event Bus | Event publication, subscription, routing |
| Message Protocol | Agent-to-agent and agent-to-system message types |
| Scheduler | Task ordering, priority, concurrency limits |
| State Machine | Deterministic workflow orchestration |

### Infrastructure Layer

Pluggable backends for storage, source control, LLM, and isolation.

| Component | Responsibility |
|-----------|---------------|
| Repository | Source control abstraction (read, write, snapshot, commit, rollback) |
| Storage | Persistence layer (SQLite → PostgreSQL) |
| Queue | Work and event queues (in-memory → NATS JetStream / Redis Streams) |
| LLM Adapter | Pluggable AI backend behind a `Brain` trait |
| Sandbox | Worker isolation (temp dir → git worktree → container) |

### Semantic Layer

Code understanding without AI.

| Component | Responsibility |
|-----------|---------------|
| Parser | AST parsing (tree-sitter) |
| Symbols | Symbol resolution and symbol graph |
| Graph | Dependency graph, ownership graph, call graph |
| Indexing | Semantic indexing for context retrieval |

### Agent Layer (Userspace)

Agents are plugin-like modules that run on the core runtime.

| Agent | Responsibility |
|-------|---------------|
| Planner | Task decomposition, architecture reasoning |
| Backend | Backend code generation and modification |
| Frontend | Frontend code generation and modification |
| Reviewer | Code review and quality checks |
| Tester | Test generation and execution |

## Key Architecture Decisions

1. **Core = OS kernel, Agents = userspace processes** — The runtime provides scheduling, isolation, and communication. Agents are ephemeral workloads that run on top.

2. **Single-process first, distributed later** — Start as a single process with message-passing internals. The actor model makes it straightforward to split across processes later.

3. **AI integration last** — Build the entire runtime with mock LLM responses first. Only connect real AI after the skeleton is stable.

4. **Event-driven, not request-driven** — Agents react to events rather than being called directly. This enables loose coupling and easy parallelism.

5. **Shared nothing between workers** — Workers operate on isolated snapshots. All state is passed explicitly through messages or the event bus.

## Context Architecture

```
Global Knowledge         ─┐
  coding rules           │
  repo structure         │  Shared across all agents
  architecture           │
                          ├─ Read-only at rest
Domain Memory            │
  backend conventions    │  Scoped to domain lead
  API contracts          │  and its workers
                          │
Task Snapshot            │
  target module          │  Scoped to single task
  direct dependencies   │  Created fresh per task
                          │
Ephemeral Context        │
  current reasoning      │  Discarded after task
                         ┘
```
