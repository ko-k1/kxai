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
- [x] `Task` struct with state machine
- [x] `Event` enum with core event types
- [x] `AgentId`, `TaskId`, `SnapshotId` identifiers
- [x] `Message` enum for agent communication

#### 1.2 Task System
- [x] Task creation and state transitions
- [ ] Dependency graph with DAG validation (struct field exists, no validation)
- [x] Priority queue
- [x] Task budget fields (tokens, time, retries — enforced at config level)

#### 1.3 Event Bus
- [x] In-process publish/subscribe (Tokio broadcast channels)
- [x] Event sourcing with append-only log
- [x] Subscription manager (SubscriberRegistry)
- [x] Causality tracking (parent event IDs in EventRecord)

#### 1.4 Agent Runtime
- [x] Agent trait and base implementation
- [x] Agent lifecycle management (spawn, fail, complete via MockWorkerAgent)
- [x] Mailbox system (command channel via mpsc)
- [x] Capability enforcement (CapabilityEnforcer wrapping Repository)

#### 1.5 Scheduler
- [ ] Topological task ordering (no DAG validation)
- [x] Worker allocation (concurrent slot management)
- [x] Concurrency limiting (worker count parameter)
- [ ] Basic load balancing (round-robin not implemented)

#### 1.6 Repository Abstraction
- [x] `Repository` trait with read/write/snapshot/commit/rollback
- [x] In-memory mock repository (for testing)
- [x] Temp-directory snapshot isolation (FilesystemRepository with ContentStore + SnapshotStore)

#### 1.7 LLM Adapter
- [x] `SamplingBackend` trait
- [x] Mock backend (returns predefined responses, ~8ms)
- [x] Configuration-based model selection (provider presets with per-provider defaults)

### Validation

- [x] Worker spawn → snapshot → mock AI think → validate → merge flow works end-to-end
- [ ] Task dependency DAG resolves correctly (dependencies field exists, not validated by scheduler)
- [x] Events are logged and replayable

### Deliverable

```
cargo run -p kxai -- task create "implement auth login" -t src/auth.rs
  → Task created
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
- [x] OpenAI-compatible API adapter (OpenAiCompatibleBackend)
- [x] Anthropic adapter (AnthropicBackend, native `tool_use`)
- [x] Gemini adapter (GeminiBackend, native `functionCall`)
- [x] 12 provider presets with per-provider defaults
- [ ] Context assembly from memory hierarchy (not implemented — mock context only)
- [x] Response parsing and action extraction (for tool calls)
- [ ] Token budget tracking (budget field exists, not enforced)
- [ ] Retry with backoff (retry field exists, simple retry only)

#### 2.2 Validation Pipeline
- [ ] AST validation (tree-sitter not integrated)
- [x] Type check integration (`cargo check` via CommandValidationPipeline)
- [x] Lint integration (`cargo clippy`)
- [x] Security policy checks (capability enforcement layer)
- [ ] Test execution (not wired)

#### 2.3 Worker Isolation
- [ ] Git worktree-based isolation (not implemented)
- [x] Concurrent worker support (scheduler slot management)
- [ ] Cleanup and resource reclamation (temp dir cleanup exists for snapshots)

#### 2.4 Observability
- [x] Structured event logging (tracing-subscriber, env-filter)
- [ ] Token usage tracking (not implemented)
- [ ] Execution timeline (events carry timestamps, no timeline UI)
- [ ] Agent tree visualization (not implemented)

#### 2.5 Memory Persistence
- [ ] SQLite-backed memory storage (not implemented)
- [ ] Global and domain memory layers (trait defined, no impl)
- [ ] Basic semantic caching (not implemented)

#### 2.6 Conversational Agent
- [x] Architecture documented (`docs/agents/conversational-agent.md`)
- [x] ADR accepted (`docs/adr/0004-conversational-agent.md`)
- [x] Core types: `Tool` trait, `ChatConfig`, `ChatEvent`, `ConversationalAgent`
- [x] Backend tool support: `tools` field on `Conversation`, native `tool_calls` in `Response`
- [x] Non-destructive tools: `search_files`, `grep_code`, `read_file`
- [x] CLI chat command (`kxai chat`)
- [x] Destructive tools: `write_file`, `run_command`
- [x] Provider-native tool calling (Anthropic `tool_use`, Gemini `functionCall`, OpenAI `tool_calls`)
- [ ] `run_coding_task` tool (spawns child WorkerAgent)
- [x] TUI chat mode (conversation pane + collapsible tool log)
- [ ] Undo system (backup files, `/undo` command)
- [ ] GUI chat mode (gpui — blocked on build)

### Validation

- [ ] Real LLM generates code that passes validation (MockWorkflowDriver used in practice)
- [ ] Token budgets are enforced (not implemented)
- [ ] Multiple workers run concurrently without conflict (single-worker default)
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
