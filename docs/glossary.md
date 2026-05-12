---
title: Glossary
tags: [reference, terminology, glossary, definitions]
related: []
glossary: [Complete terminology reference across 60+ terms]
priority: required
reading_order: 0
---

# Glossary

## A

**Action** — A concrete operation produced by an agent (modify file, create file, delete file, send message). The basic unit of agent output.

**Actor** — A computational entity with private state, a mailbox for message receipt, and asynchronous message-driven execution. The agent model is built on actors.

**ADR (Architecture Decision Record)** — A document capturing an architectural decision, its context, rationale, and consequences. Stored in `docs/adr/`.

**Agent** — A stateful, event-driven actor with scoped capabilities. An agent is NOT an LLM — it is a runtime entity that may use an LLM as its inference engine.

**Agent Explosion** — A failure mode where the coordinator spawns too many agents simultaneously, overwhelming system resources.

**Agent Hierarchy** — The 3-tier structure: Root Coordinator → Domain Lead → Worker.

**Agent Runtime** — The core runtime component that manages agent lifecycle (spawn, execute, suspend, destroy).

**Append-Only Log** — The event store where all system events are recorded in order. Enables replay, rollback, and audit.

## B

**Brain** — The trait that abstracts LLM invocation. `async fn think(&self, input: Context) -> Response;`. Implementations include OpenAI, Anthropic, mock, and local models.

**Budget** — Resource limits assigned per task: token budget, time budget, retry budget.

## C

**Capability** — A permission granted to an agent, defined as a resource pattern + allowed actions.

**Capability Security** — The security model where agents have explicit, scoped permissions enforced at every operation.

**Change Proposal** — A packaged set of file changes produced by a worker, submitted for validation and merge.

**CLI** — Command-line interface for interacting with the system (`kxai task create`, `kxai status`, etc.).

**Code Graph** — The semantic index's graph of code relationships: dependency graph, call graph, ownership graph, trait implementation graph.

**Commit** — The act of merging a validated change proposal into the main codebase.

**Complexity Score** — A deterministic score (0.0–1.0) measuring task complexity, used for model routing and priority.

**Consistency Level** — The strength of consistency guarantee for a resource: Strong, Eventual, or Causal.

**Context** — The information passed to an agent/LLM for a task. Composed from memory layers and compressed by the knowledge compression pipeline.

**Context Assembly** — The process of constructing the optimal context for a task from the memory hierarchy.

**Context Pollution** — Degradation of AI response quality caused by irrelevant or outdated information in the context.

**Coordinator** — The root agent that manages task decomposition, agent spawning, resource allocation, and conflict resolution.

**CRDT (Conflict-Free Replicated Data Type)** — A data structure that allows concurrent edits that mathematically guarantee convergence without coordination.

## D

**DAG (Directed Acyclic Graph)** — The structure of task dependencies. A task DAG must have no cycles.

**Deadlock** — A state where two agents each hold a lock the other needs. Detected via wait-for graph cycle detection.

**Dependency Pruning** — Removing unnecessary dependency files from context to reduce token usage.

**Deterministic Core** — The components of the system that are fully deterministic and testable: scheduler, event bus, validation pipeline, repository, semantic index.

**Domain** — A logical boundary grouping related code (e.g., "auth", "api", "frontend"). Each domain is owned by a domain lead agent.

**Domain Lead** — A long-lived agent that owns domain context and manages workers within its domain.

**Domain Memory** — The memory layer containing domain-specific knowledge (conventions, API contracts, schemas).

## E

**Ephemeral Context** — The current LLM context window. Discarded after each inference call.

**Episodic Memory** — Records of past events and outcomes. Used to avoid repeating past mistakes.

**Event** — A typed message on the event bus representing something that happened in the system.

**Event Bus** — The publish/subscribe communication backbone. All agent and system communication goes through it.

**Event Sourcing** — Storing all state changes as an append-only sequence of events. Enables full auditability and replay.

## F

**Failure Mode** — A specific way the system can fail. Each failure mode has defined detection, recovery, and prevention mechanisms.

**Fallback Chain** — The ordered list of models to try when a task fails (e.g., fast → balanced → powerful → human).

## G

**Global Memory** — The top-level memory layer containing repository-wide knowledge (coding rules, architecture, structure).

## H

**Human Checkpoint** — A point in the workflow where human approval is required before proceeding.

## I

**Impact Analysis** — Deterministic analysis of what breaks if a given file/symbol changes. Uses the semantic index.

**Isolation** — The principle that workers operate on isolated snapshots and cannot interfere with each other.

## K

**Knowledge Compression** — The process of reducing context to the minimal semantic subset before LLM invocation.

## L

**LLM (Large Language Model)** — The inference engine used by agents for semantic reasoning. Treated as a pluggable component behind the Brain trait.

**Lock** — A mechanism to prevent conflicting concurrent modifications. See Semantic Lock.

## M

**Mailbox** — An agent's message queue. Incoming messages are buffered and processed asynchronously.

**Memory Hierarchy** — The 4-layer memory structure: Global → Domain → Task → Ephemeral.

**Memory Pollution** — See Context Pollution.

**Merge** — The process of integrating a validated change proposal into the main codebase.

**Message** — A typed communication unit between agents (TaskRequest, TaskResult, CapabilityRequest, etc.).

**Model Router** — The component that selects which LLM to use for a given task based on type, complexity, and cost.

**Model Tier** — A category of LLM capability/cost: Fast, Balanced, Powerful, Specialized.

**MVCC (Multi-Version Concurrency Control)** — Database-inspired isolation mechanism where each worker sees a consistent snapshot of the repository.

## N

**Negotiation Protocol** — A future mechanism for resolving disagreements between agents (voting, arbitration, compromise).

## O

**Observability** — The system's ability to expose internal state through tracing, metrics, logging, and reasoning traces.

**Ownership** — The assignment of code resources to specific domains or agents. Only the owner can make mutable changes.

## P

**Parallelism Detection** — The scheduler's ability to identify tasks that can run concurrently without resource conflicts.

**Pending** — Task state: created but dependencies are not yet resolved.

**Priority** — A numeric value (0–255) determining task ordering in the queue.

**Prompt Injection** — A security attack where user content in the prompt subverts system instructions.

## Q

**Queue** — The task queue. Tasks wait here until a worker is available.

## R

**Reasoning Log** — The record of an AI's reasoning for a decision. Attached to events in the event sourcing log.

**Repository** — The source control abstraction layer. Provides read/write/snapshot/commit/rollback without exposing git directly.

**Retry** — Task state: a previous attempt failed and the task is being re-executed.

**Root Coordinator** — The top-level coordinator agent that manages the entire system.

## S

**Sandbox** — The isolation mechanism for worker execution (tempdir, worktree, container, microVM).

**Scheduler** — The deterministic component that manages task ordering, resource allocation, and execution planning.

**Semantic Conflict** — A conflict where a change breaks a meaning-level contract (trait, interface, schema) even if no file lines overlap.

**Semantic Index** — The deterministic code understanding layer: AST parsing, symbol resolution, code graphs, impact analysis.

**Semantic Lock** — A lock on a meaning-level resource (trait, interface, schema) rather than a file.

**Semantic Memory** — High-level knowledge about coding style, architecture decisions, and design tradeoffs.

**Snapshot** — An isolated, immutable view of the repository at a point in time, given to a worker for exclusive access.

**Spawn** — The act of creating a new agent instance for a task.

**Structural Memory** — Knowledge of the codebase's physical and logical structure: module graph, symbol table, dependencies.

**Suspension** — A paused agent state that preserves state and snapshot without consuming execution resources.

**SystemError** — The top-level error type encompassing all system errors (Task, Agent, Repository, LLM, etc.).

## T

**Task** — A unit of work in the system. Has a kind, state, priority, dependencies, and budget.

**Task Graph** — The DAG of task dependencies. The scheduler traverses this graph to determine execution order.

**Task Memory** — Task-specific context assembled fresh for each task. Discarded on completion.

**Token Budget** — A limit on the number of LLM tokens a task can consume. Prevents token runaway.

**Trace** — A record of a single operation's execution, including timing, tokens, and errors.

**Trait Implementation Graph** — A code graph tracking which types implement which traits. Used for semantic conflict detection.

**tree-sitter** — The parser framework used for deterministic AST parsing and semantic analysis.

## V

**Validation Pipeline** — The multi-stage deterministic check (AST → TypeCheck → Lint → Security → Tests) before any merge.

## W

**WAL (Write-Ahead Log)** — The appendix-only reasoning log, analogous to database WALs. Enables rollback and replay.

**Worker** — An ephemeral agent that executes a single task and is then destroyed.

**Working Memory** — The current task's active reasoning state. Ephemeral and task-scoped.
