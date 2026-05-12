---
title: Documentation Index
description: AI-friendly manifest of all documentation. Machine-parseable metadata for every document in the kxai system.
---

# Documentation Index

This index provides structured metadata for every document in the kxai system. Each entry includes the document's purpose, key concepts defined, cross-references to related documents, and practical usage guidance.

## How to Use This Index

- **task_type**: What kind of question this document answers (design, reference, architecture, decision, howto, concept, reference, roadmap)
- **concepts**: Key terms defined in this document — link to glossary.md
- **depends_on**: Documents that should be read before this one
- **referenced_by**: Documents that reference this one
- **contains_decisions**: Whether this document records architectural decisions

---

## Core Documents

### vision.md
```yaml
title: Vision
task_type: concept
priority: required
reading_order: 1
concepts:
  - AI is cognition, not infrastructure
  - System-first, AI-assisted
  - Deterministic core
  - AI as exception handler
depends_on: []
referenced_by: [architecture.md, workflow.md]
contains_decisions: false
```

### architecture.md
```yaml
title: Architecture
task_type: concept
priority: required
reading_order: 2
concepts:
  - Three-layer hierarchy (Root → Lead → Worker)
  - Event bus architecture
  - Context architecture (Global → Domain → Task → Ephemeral)
  - Layer breakdown (Core, Infrastructure, Semantic, Agent)
depends_on: [vision.md]
referenced_by: [agent-model.md, event-system.md, scheduler.md, project-structure.md]
contains_decisions: false
```

### agent-model.md
```yaml
title: Agent Model
task_type: concept
priority: required
reading_order: 3
concepts:
  - Agent as Stateful Actor
  - Agent ≠ LLM
  - Agent hierarchy (Root, Domain Lead, Worker)
  - Agent lifecycle (Spawn, Assemble, Execute, Suspend, Validate, Complete)
  - Capability security
  - Communication via message passing
depends_on: [architecture.md, event-system.md]
referenced_by: [security-model.md, workflow.md, agent-model.md]
contains_decisions: false
```

### glossary.md
```yaml
title: Glossary
task_type: reference
priority: required
reading_order: 0  # Reference, read as needed
concepts:
  - Complete terminology reference (60+ terms)
  - Cross-references to defining documents for each term
depends_on: []
referenced_by: [ALL DOCUMENTS]
contains_decisions: false
```

---

## System Component Documents

### event-system.md
```yaml
title: Event System
task_type: reference
priority: required
reading_order: 4
concepts:
  - Event-driven architecture
  - Core event types (Task, Agent, Repository, Build, Semantic, System)
  - Error type hierarchy (SystemError with 10+ variants)
  - Event sourcing (append-only log)
  - Subscription model
  - Event schema evolution
depends_on: [architecture.md]
referenced_by: [agent-model.md, scheduler.md, workflow.md, observability.md]
contains_decisions: false
```

### task-system.md
```yaml
title: Task System
task_type: reference
priority: required
reading_order: 4
concepts:
  - Task struct (id, kind, state, priority, dependencies, budget)
  - Task state machine (Pending → Queued → Running → Passed/Merged or Failed/Retry)
  - Dependency DAG
  - Task budget (tokens, time, retries)
  - Retry exhaustion handling
  - Deterministic validation (6-stage pipeline)
depends_on: [architecture.md]
referenced_by: [scheduler.md, workflow.md, consistency-model.md, failure-mode.md]
contains_decisions: false
```

### memory-model.md
```yaml
title: Memory Model
task_type: concept
priority: required
reading_order: 5
concepts:
  - Memory hierarchy (Global → Domain → Task → Ephemeral)
  - Memory by function (Structural, Episodic, Semantic, Working)
  - Functional-to-hierarchy mapping
  - TTL and eviction policy per layer
  - Context assembly algorithm (7-step pipeline)
  - Cache strategy (L1/L2/L3, invalidation)
depends_on: [architecture.md, semantic-indexing.md]
referenced_by: [knowledge-compression.md, workflow.md]
contains_decisions: false
```

### consistency-model.md
```yaml
title: Consistency Model
task_type: concept
priority: required
reading_order: 5
concepts:
  - Semantic consistency over file consistency
  - Task transaction model (BEGIN, snapshot, validate, COMMIT/ROLLBACK)
  - Semantic locking (trait, interface, schema, domain levels)
  - Conflict detection (5 levels: line, symbol, interface, ownership, semantic)
  - MVCC-like snapshots
  - Consistency levels (Strong, Eventual, Causal)
depends_on: [architecture.md, task-system.md]
referenced_by: [scheduler.md, workflow.md, repository-model.md]
contains_decisions: false
```

### workflow.md
```yaml
title: Workflow
task_type: howto
priority: required
reading_order: 3
concepts:
  - End-to-end execution flow (8 steps)
  - AI invocation as exception handling
  - Validation pipeline (6 checks)
  - Commit proposal and merge/reject flow
  - Human checkpoints
  - Observability per step
depends_on: [vision.md, architecture.md, agent-model.md, task-system.md]
referenced_by: [testing-strategy.md, interaction-model.md]
contains_decisions: false
```

### repository-model.md
```yaml
title: Repository Model
task_type: reference
priority: required
reading_order: 6
concepts:
  - Repository trait abstraction (read, write, snapshot, commit, rollback)
  - Snapshot isolation strategies (tempdir, worktree, container, virtual)
  - Change proposal pipeline
  - Git integration (gitoxide/libgit2)
  - File system abstraction for semantic analysis
depends_on: [architecture.md]
referenced_by: [consistency-model.md, security-model.md, project-structure.md]
contains_decisions: false
```

---

## Cross-Cutting Documents

### coding-restriction.md
```yaml
title: Coding Restrictions
task_type: reference
priority: required
reading_order: 6
concepts:
  - Allowed vs Denied operations matrix by agent type
  - General coding restrictions (file size, code quality, semantic integrity)
  - Agent-scope enforcement rules
  - Validation gate requirements (6-stage pipeline)
  - Budget constraints (tokens, time, retries)
  - Forbidden patterns (code execution, system access, state mutation, bypass)
  - Human escalation triggers
depends_on: [security-model.md, agent-model.md]
referenced_by: [project-manager.md]
contains_decisions: false
```

### configuration.md
```yaml
title: Configuration
task_type: reference
priority: required
reading_order: 7
concepts:
  - Configuration layers (defaults → file → env → CLI)
  - kxai.toml config file format (12 sections)
  - Environment variables (13 variables)
  - CLI flags and commands
  - Startup validation
depends_on: [architecture.md]
referenced_by: [project-structure.md]
contains_decisions: false
```

### error-handling.md
```yaml
title: Error Handling
task_type: reference
priority: required
reading_order: 7
concepts:
  - Error type hierarchy (SystemError tree)
  - Error propagation pattern (LLM → Agent → System)
  - Recovery strategies (Retry, Escalate, Rollback, Cancel, Wait)
  - Error-to-recovery mapping table
  - Cascading failure rules
  - Logging conventions
  - Edge cases (poisoned agent, split-brain)
depends_on: [event-system.md, task-system.md]
referenced_by: [failure-mode.md, observability.md]
contains_decisions: false
```

### model-router.md
```yaml
title: Model Router
task_type: reference
priority: required
reading_order: 7
concepts:
  - Task-to-model mapping by kind + complexity
  - Model tier hierarchy (Fast, Balanced, Powerful, Specialized)
  - Complexity scoring (8 factors, 0.0-1.0)
  - Cost escalation flow (cheap first, escalate on failure)
  - Fallback chain per task type
  - Provider abstraction (Anthropic, OpenAI, Google, Local)
  - Observability of routing decisions
depends_on: [task-system.md, workflow.md]
referenced_by: [scheduler.md, failure-mode.md]
contains_decisions: false
```

### project-manager.md
```yaml
title: Project Manager
task_type: howto
priority: required
reading_order: 5
concepts:
  - Task decomposition into TaskKind units
  - Dependency planning (implicit, explicit, DAG construction)
  - Workflow state transitions and state management rules
  - Handoff protocol between agents (contract, rules, example)
  - Progress tracking per step and human-facing reporting
  - Quality gates (6-stage pipeline + additional rules)
  - Human escalation criteria (12 conditions with protocol)
  - Decision record (ADR) guidelines
depends_on: [workflow.md, task-system.md]
referenced_by: []
contains_decisions: false
```

### scheduler.md
```yaml
title: Scheduler
task_type: concept
priority: required
reading_order: 6
concepts:
  - Task graph processing (DAG resolution, topological sort)
  - Parallelism detection (semantic conflict checking)
  - Resource allocation (worker limits, token budgets, locks)
  - Priority assignment (user priority, criticality, urgency, depth)
  - DBMS query-planner approach
  - Scheduler loop (event-driven)
depends_on: [task-system.md, consistency-model.md, event-system.md]
referenced_by: [workflow.md, future-directions.md]
contains_decisions: false
```

### security-model.md
```yaml
title: Security Model
task_type: reference
priority: required
reading_order: 5
concepts:
  - Capability security (resource + action scope)
  - Sandbox isolation (4 levels from tempdir to microVM)
  - Prompt injection prevention (3 defense layers)
  - Threat model (7 identified threats)
  - Capability violation response
  - Secrets management
  - Audit trail for security events
depends_on: [agent-model.md, repository-model.md]
referenced_by: [configuration.md, failure-mode.md]
contains_decisions: false
```

### observability.md
```yaml
title: Observability
task_type: reference
priority: required
reading_order: 6
concepts:
  - Tracing architecture (span tree, parent IDs)
  - Agent tree visualization
  - Reasoning log (per-inference decision trace)
  - Metrics collection (per-agent, per-task, system-wide)
  - Structured logging conventions
  - Distributed tracing (OpenTelemetry, Phase 5)
depends_on: [event-system.md, workflow.md]
referenced_by: [model-router.md, scheduler.md]
contains_decisions: false
```

### semantic-indexing.md
```yaml
title: Semantic Indexing
task_type: concept
priority: required
reading_order: 5
concepts:
  - tree-sitter AST parsing (incremental, multi-language)
  - Symbol table (name, kind, module, span, visibility, references)
  - Code graphs (dependency, call, ownership, trait implementation)
  - Impact analysis ("what breaks if this changes")
  - Cache strategy (incremental update, invalidation)
  - Integration points (scheduler, repository, consistency, memory)
depends_on: [architecture.md]
referenced_by: [knowledge-compression.md, memory-model.md, consistency-model.md]
contains_decisions: false
```

### knowledge-compression.md
```yaml
title: Knowledge Compression
task_type: concept
priority: recommended
reading_order: 7
concepts:
  - Compression pipeline (5 stages: scope, prune, reduce, summarize, score)
  - Dependency pruning rules
  - Graph reduction to minimal relevant subgraph
  - Summarization vs full content decision
  - Relevance scoring (0.0-1.0 with token budget enforcement)
  - Compression ratios per memory layer
  - Context assembly flow
depends_on: [memory-model.md, semantic-indexing.md]
referenced_by: [workflow.md, model-router.md]
contains_decisions: false
```

### interaction-model.md
```yaml
title: Interaction Model
task_type: reference
priority: required
reading_order: 6
concepts:
  - CLI commands (task, agent, system control, observability, configuration)
  - Web dashboard
  - REST API
  - Event-driven control for advanced users
depends_on: [workflow.md, configuration.md]
referenced_by: []
contains_decisions: false
```

### failure-mode.md
```yaml
title: Failure Mode Catalog
task_type: reference
priority: required
reading_order: 6
concepts:
  - 20 identified failure modes with severity ratings
  - Each mode: description, detection, recovery, prevention
  - Failure response matrix (9 strategies × 20 modes)
  - Categories: Coordination, Quality, Structural, AI, Security, Resource, Logic
depends_on: [error-handling.md, consistency-model.md, security-model.md]
referenced_by: [testing-strategy.md, error-handling.md]
contains_decisions: false
```

---

## Development Documents

### testing-strategy.md
```yaml
title: Testing Strategy
task_type: howto
priority: required
reading_order: 7
concepts:
  - 3 testing levels (Unit, Integration with Mock LLM, AI Quality)
  - Mock-first development workflow
  - Phase-based coverage targets
  - CI pipeline definition
  - What NOT to test
depends_on: [workflow.md, agent-model.md]
referenced_by: [roadmap.md]
contains_decisions: false
```

### project-structure.md
```yaml
title: Project Structure
task_type: reference
priority: required
reading_order: 0  # Implementation reference
concepts:
  - Crate dependency rules (core has zero deps)
  - Role vs runtime separation
  - Feature flags for backend selection
  - Single-process first architecture
  - Dependency direction graph (shared → core → semantic → infrastructure → agents → apps)
depends_on: [architecture.md, configuration.md]
referenced_by: []
contains_decisions: false
```

---

## Planning Documents

### roadmap.md
```yaml
title: Roadmap
task_type: roadmap
priority: required
reading_order: 1
concepts:
  - 5-phase implementation plan
  - Phase 1: Runtime Skeleton
  - Phase 2: Single-Agent Execution
  - Phase 3: Semantic Indexing
  - Phase 4: Multi-Agent Coordination
  - Phase 5: Distributed System
  - Future Directions (brief)
  - Anti-patterns to avoid
depends_on: [vision.md, architecture.md]
referenced_by: [testing-strategy.md]
contains_decisions: false
```

### future-directions.md
```yaml
title: Future Directions
task_type: roadmap
priority: optional
reading_order: 9
concepts:
  - Self-improving scheduler (learn from execution history)
  - Recursive agent spawning (AI creates sub-AI)
  - Negotiation protocol (voting, arbitration)
  - CRDT-based collaboration
  - Discord/Slack bot interface
  - IDE plugins
  - Custom Agent SDK
  - Distributed build cache
  - Multi-repository support
depends_on: [roadmap.md, scheduler.md, consistency-model.md]
referenced_by: []
contains_decisions: false
```

---

## Architecture Decision Records

### adr/0001-event-driven-runtime.md
```yaml
title: ADR-0001 Event-Driven Runtime
task_type: decision
priority: required
reading_order: 3
status: Accepted (Phase 1)
concepts:
  - Decision: Event-driven over RPC
  - Rationale: Loose coupling, natural parallelism, audit trail
  - Consequences: Eventual consistency complexity, tracing requirement
depends_on: [architecture.md]
referenced_by: [event-system.md]
contains_decisions: true
```

### adr/0002-actor-model.md
```yaml
title: ADR-0002 Actor Model for Agents
task_type: decision
priority: required
reading_order: 3
status: Accepted (Phase 1)
concepts:
  - Decision: Agents as actors with isolated state
  - Rationale: Maps to Rust ownership, message-passing culture, supervision trees
  - Consequences: Timeout handling required, message flow debugging complexity
depends_on: [architecture.md, adr/0001-event-driven-runtime.md]
referenced_by: [agent-model.md]
contains_decisions: true
```

### adr/0003-semantic-locking.md
```yaml
title: ADR-0003 Semantic Locking
task_type: decision
priority: recommended
reading_order: 6
status: Accepted (Phase 3)
concepts:
  - Decision: Semantic-level locking over file-level
  - Rationale: AI agents break interfaces without touching same files
  - Consequences: Tree-sitter dependency, granularity tuning challenge
depends_on: [consistency-model.md, semantic-indexing.md]
referenced_by: [consistency-model.md]
contains_decisions: true
```

---

## Reading Paths

### Required Reading (New Developer)
```
glossary.md
  → vision.md
  → roadmap.md
  → architecture.md
  → agent-model.md
  → security-model.md
  → coding-restriction.md
  → workflow.md
  → task-system.md
  → project-manager.md
  → event-system.md
```

### System Design (Architect)
```
vision.md
  → architecture.md
  → consistency-model.md
  → memory-model.md
  → semantic-indexing.md
  → scheduler.md
  → knowledge-compression.md
```

### Implementation (Phase 1)
```
architecture.md
  → project-structure.md
  → task-system.md
  → event-system.md
  → agent-model.md
  → repository-model.md
  → security-model.md
  → coding-restriction.md
  → workflow.md
  → project-manager.md
  → configuration.md
  → error-handling.md
  → testing-strategy.md
```

### Operations
```
configuration.md
  → error-handling.md
  → failure-mode.md
  → observability.md
  → security-model.md
```

### Decision Records
```
adr/0001-event-driven-runtime.md
  → adr/0002-actor-model.md
  → adr/0003-semantic-locking.md
```
