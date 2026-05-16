---
title: Roadmap
tags: [roadmap, planning, phases, milestones]
related: [../vision/vision.md, ../architecture/architecture.md, ../quality/testing-strategy.md]
glossary: [Roadmap, Phase, Implementation Plan, Anti-pattern]
priority: required
reading_order: 1
---

# Roadmap

## Overview

The project follows a **docs-first, runtime-first, AI-last** approach. Each phase builds on the previous one, and each phase produces a working (testable) system.

```
Phase 1: Runtime Skeleton    ████████░░░░   (docs + core infrastructure)
Phase 2: Single Agent        ████████░░░░   (end-to-end with mock LLM)
Phase 3: Semantic Indexing   ████████░░░░   (code understanding)
Phase 4: Multi-Agent         ████████░░░░   (coordination)
Phase 5: Distributed         ████████░░░░   (scaling)
```

## Phase 1: Runtime Skeleton

**Goal:** Working single-process runtime with task system, event bus, and agent lifecycle. LLM responses are mocked.

### Components

#### 1.1 Core Types
- [ ] `Task` struct with state machine
- [ ] `Event` enum with core event types
- [ ] `AgentId`, `TaskId`, `SnapshotId` identifiers
- [ ] `Message` enum for agent communication

#### 1.2 Task System
- [ ] Task creation and state transitions
- [ ] Dependency graph with DAG validation
- [ ] Priority queue
- [ ] Task budget enforcement (timeout, retries)

#### 1.3 Event Bus
- [ ] In-process publish/subscribe (Tokio broadcast channels)
- [ ] Event sourcing with append-only log
- [ ] Subscription manager
- [ ] Causality tracking (parent event IDs)

#### 1.4 Agent Runtime
- [ ] Agent trait and base implementation
- [ ] Agent lifecycle management (spawn, ready, complete, fail)
- [ ] Mailbox system
- [ ] Capability enforcement

#### 1.5 Scheduler
- [ ] Topological task ordering
- [ ] Worker allocation
- [ ] Concurrency limiting
- [ ] Basic load balancing (round-robin)

#### 1.6 Repository Abstraction
- [ ] `Repository` trait with read/write/snapshot/commit/rollback
- [ ] In-memory mock repository (for testing)
- [ ] Temp-directory snapshot isolation

#### 1.7 LLM Adapter
- [ ] `Brain` trait (think method)
- [ ] Mock brain (returns predefined responses)
- [ ] Configuration-based model selection

### Validation

- [ ] Worker spawn → snapshot → mock AI think → validate → merge flow works end-to-end
- [ ] Task dependency DAG resolves correctly
- [ ] Events are logged and replayable

### Deliverable

```
cargo run -- --task "implement auth login"
  → Task created
  → Dependencies resolved
  → Worker spawned (mock LLM)
  → Snapshot created
  → Mock AI response applied
  → Validation (cargo check)
  → Commit proposal
```

## Phase 2: Single-Agent Execution

**Goal:** End-to-end execution with real AI integration for a single agent. Production-grade validation pipeline.

### Components

#### 2.1 Real LLM Integration
- [ ] OpenAI-compatible API adapter
- [ ] Context assembly from memory hierarchy
- [ ] Response parsing and action extraction
- [ ] Token budget tracking
- [ ] Retry with backoff

#### 2.2 Validation Pipeline
- [ ] AST validation (tree-sitter)
- [ ] Type check integration (`cargo check`, `tsc`)
- [ ] Lint integration (`clippy`, `eslint`)
- [ ] Security policy checks
- [ ] Test execution

#### 2.3 Worker Isolation
- [ ] Git worktree-based isolation
- [ ] Concurrent worker support
- [ ] Cleanup and resource reclamation

#### 2.4 Observability
- [ ] Structured event logging
- [ ] Token usage tracking
- [ ] Execution timeline
- [ ] Agent tree visualization

#### 2.5 Memory Persistence
- [ ] SQLite-backed memory storage
- [ ] Global and domain memory layers
- [ ] Basic semantic caching

### Validation

- [ ] Real LLM generates code that passes validation
- [ ] Token budgets are enforced
- [ ] Multiple workers run concurrently without conflict
- [ ] Failure recovery works (timeout → retry → escalate)

## Phase 3: Semantic Indexing

**Goal:** Code understanding without AI. The system can analyze code structure, detect relationships, and determine change impact deterministically.

### Components

#### 3.1 Parser Integration (tree-sitter)
- [ ] AST parsing for target languages (Rust first)
- [ ] Incremental parsing (update on file change)
- [ ] Multi-language support

#### 3.2 Symbol Resolution
- [ ] Symbol table per module
- [ ] Cross-module reference resolution
- [ ] Type resolution (where possible)

#### 3.3 Code Graph
- [ ] Dependency graph (import/module relationships)
- [ ] Call graph (function call relationships)
- [ ] Ownership graph (which domain owns what)
- [ ] Trait implementation graph

#### 3.4 Impact Analysis
- [ ] "What breaks if this changes?" analysis
- [ ] Affected module detection
- [ ] Test file mapping (which tests cover what)

#### 3.5 Semantic Locking
- [ ] Resource ownership tracking
- [ ] Semantic conflict detection (trait changes, interface breaks)
- [ ] Lock acquisition and release protocol

### Validation

- [ ] Symbol resolution matches compiler output
- [ ] Impact analysis correctly predicts build failures
- [ ] Semantic locking prevents cross-domain violations
- [ ] Context pruning reduces token usage by 50%+

## Phase 4: Multi-Agent Coordination

**Goal:** Multiple agents working in parallel with coordinator orchestration.

### Components

#### 4.1 Hierarchical Agents
- [ ] Root coordinator with global planning
- [ ] Domain leads with ownership
- [ ] Worker agents with ephemeral lifecycle

#### 4.2 Agent-to-Agent Communication
- [ ] Peer-to-peer messaging within domains
- [ ] Cross-domain communication through leads
- [ ] Message routing and delivery guarantees

#### 4.3 Semantic Consistency
- [ ] Transaction-like task execution (begin, read, modify, validate, commit)
- [ ] MVCC-style snapshot isolation
- [ ] Deadlock detection and resolution
- [ ] Automatic conflict resolution where possible

#### 4.4 Planning Agent
- [ ] Task decomposition into sub-tasks
- [ ] Dependency DAG generation from natural language specs
- [ ] Resource estimation (files affected, token cost, time)

#### 4.5 Review Agent
- [ ] Automated code review on commits
- [ ] Semantic review suggestions
- [ ] Integration with validation pipeline

### Validation

- [ ] Two workers can modify different files concurrently
- [ ] Workers detect conflicts on shared resource changes
- [ ] Coordinator correctly merges multiple proposals
- [ ] Token cost scales sub-linearly with task count

## Phase 5: Distributed System

**Goal:** Multi-process, multi-machine deployment with NATS event bus and PostgreSQL storage.

### Components

#### 5.1 NATS Event Bus
- [ ] Replace in-process channels with NATS JetStream
- [ ] Distributed event sourcing
- [ ] Consumer groups for worker pools
- [ ] Exactly-once delivery semantics

#### 5.2 PostgreSQL Storage
- [ ] Replace SQLite with PostgreSQL
- [ ] Connection pooling
- [ ] Migration management
- [ ] Query optimization for graph queries

#### 5.3 Distributed Worker Pool
- [ ] Multiple worker processes on multiple machines
- [ ] Shared task queue
- [ ] Worker health checking and auto-recovery
- [ ] Load-aware scheduling

#### 5.4 Distributed Tracing
- [ ] End-to-end trace visualization
- [ ] Performance bottleneck detection
- [ ] Token cost attribution per task/agent

#### 5.5 Cost-Aware Scheduling
- [ ] Model routing (cheap first, escalation)
- [ ] Token budget tracking across workers
- [ ] Cost limits per task/session
- [ ] Failure probability estimation

### Validation

- [ ] Workers on different machines coordinate correctly
- [ ] Event sourcing works across process boundaries
- [ ] System handles partial failure (worker crash recovery)
- [ ] Horizontal scaling improves throughput linearly
- [ ] Token costs are predictable and controllable

## Future Directions

Beyond Phase 5, potential areas:

- **Self-improving scheduler** — Learn which agent configurations have highest success rate for specific task types
- **CRDT-based collaboration** — Fully decentralized eventual consistency for maximum parallelism
- **AI creates sub-AI** — Recursive agent spawning for complex task hierarchies
- **Discord/slack bot integration** — Natural language system control
- **IDE plugin** — VS Code, JetBrains integration
- **Custom agent SDK** — Third-party agent development

## Anti-Patterns to Avoid

- Adding real LLM integration before the runtime is stable
- Building distributed features before the single-process version works
- Letting AI drive the workflow (AI is cognition, not infrastructure)
- Shared mutable state between agents
- Giving agents unrestricted file access
- Making the system synchronous (blocking on AI responses)
- Premature optimization (start simple, measure, then optimize)
