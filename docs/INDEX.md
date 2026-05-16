---
title: Documentation Index
description: AI-friendly manifest of all documentation. Machine-parseable metadata for every document in the kxai system.
---

# Documentation Index

This index provides structured metadata for every document in the kxai system. Each entry includes the document's purpose, key concepts defined, cross-references to related documents, and practical usage guidance.

## Directory Structure

Documents are organized into category directories by concern:

| Directory | Contents |
|-----------|----------|
| `vision/` | Philosophy, roadmap, future directions |
| `architecture/` | System structure, crate layout, configuration |
| `core/` | Runtime components: tasks, scheduler, events, repository, security, consistency, workflow |
| `agents/` | Agent model, memory hierarchy, interaction surfaces |
| `quality/` | Testing, error handling, failure modes, coding restrictions |
| `operations/` | Observability, model routing, knowledge compression, semantic indexing, project management |
| `adr/` | Architecture Decision Records |

Cross-references between docs use relative paths (`../category/file.md`). The two root-level files — `INDEX.md` (this file) and `glossary.md` — reference others as `category/file.md`.

## How to Use This Index

- **task_type**: What kind of question this document answers (design, reference, architecture, decision, howto, concept, reference, roadmap)
- **concepts**: Key terms defined in this document — link to glossary.md
- **depends_on**: Documents that should be read before this one
- **referenced_by**: Documents that reference this one
- **contains_decisions**: Whether this document records architectural decisions

---

## Core Documents

### vision/vision.md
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
referenced_by: [architecture/architecture.md, core/workflow.md]
contains_decisions: false
```

### architecture/architecture.md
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
depends_on: [vision/vision.md]
referenced_by: [agents/agent-model.md, core/event-system.md, core/scheduler.md, architecture/project-structure.md]
contains_decisions: false
```

### agents/agent-model.md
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
depends_on: [architecture/architecture.md, core/event-system.md]
referenced_by: [core/security-model.md, core/workflow.md, agents/agent-model.md]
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

### core/event-system.md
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
depends_on: [architecture/architecture.md]
referenced_by: [agents/agent-model.md, core/scheduler.md, core/workflow.md, operations/observability.md]
contains_decisions: false
```

### core/task-system.md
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
depends_on: [architecture/architecture.md]
referenced_by: [core/scheduler.md, core/workflow.md, core/consistency-model.md, quality/failure-mode.md]
contains_decisions: false
```

### agents/memory-model.md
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
depends_on: [architecture/architecture.md, operations/semantic-indexing.md]
referenced_by: [operations/knowledge-compression.md, core/workflow.md]
contains_decisions: false
```

### core/consistency-model.md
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
depends_on: [architecture/architecture.md, core/task-system.md]
referenced_by: [core/scheduler.md, core/workflow.md, core/repository-model.md]
contains_decisions: false
```

### core/workflow.md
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
depends_on: [vision/vision.md, architecture/architecture.md, agents/agent-model.md, core/task-system.md]
referenced_by: [quality/testing-strategy.md, agents/interaction-model.md]
contains_decisions: false
```

### core/repository-model.md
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
depends_on: [architecture/architecture.md]
referenced_by: [core/consistency-model.md, core/security-model.md, architecture/project-structure.md]
contains_decisions: false
```

---

## Cross-Cutting Documents

### quality/coding-restriction.md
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
depends_on: [core/security-model.md, agents/agent-model.md]
referenced_by: [operations/project-manager.md]
contains_decisions: false
```

### architecture/configuration.md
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
depends_on: [architecture/architecture.md]
referenced_by: [architecture/project-structure.md]
contains_decisions: false
```

### quality/error-handling.md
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
depends_on: [core/event-system.md, core/task-system.md]
referenced_by: [quality/failure-mode.md, operations/observability.md]
contains_decisions: false
```

### operations/model-router.md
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
depends_on: [core/task-system.md, core/workflow.md]
referenced_by: [core/scheduler.md, quality/failure-mode.md]
contains_decisions: false
```

### operations/project-manager.md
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
depends_on: [core/workflow.md, core/task-system.md]
referenced_by: []
contains_decisions: false
```

### core/scheduler.md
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
depends_on: [core/task-system.md, core/consistency-model.md, core/event-system.md]
referenced_by: [core/workflow.md, vision/future-directions.md]
contains_decisions: false
```

### core/security-model.md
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
depends_on: [agents/agent-model.md, core/repository-model.md]
referenced_by: [architecture/configuration.md, quality/failure-mode.md]
contains_decisions: false
```

### operations/observability.md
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
depends_on: [core/event-system.md, core/workflow.md]
referenced_by: [operations/model-router.md, core/scheduler.md]
contains_decisions: false
```

### operations/self-contained.md
```yaml
title: Self-Contained
task_type: concept
priority: required
reading_order: 2
concepts:
  - Zero-external-dependency design
  - Build isolation (no env vars, no native libs)
  - Runtime isolation (no databases, no queues, no required services)
  - Platform isolation (cross-platform, zero #[cfg] guards)
  - Test isolation (tempfile/in-memory, no external services)
depends_on: [architecture/architecture.md, core/repository-model.md]
referenced_by: [architecture/configuration.md]
contains_decisions: false
```

### operations/semantic-indexing.md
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
depends_on: [architecture/architecture.md]
referenced_by: [operations/knowledge-compression.md, agents/memory-model.md, core/consistency-model.md]
contains_decisions: false
```

### operations/knowledge-compression.md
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
depends_on: [agents/memory-model.md, operations/semantic-indexing.md]
referenced_by: [core/workflow.md, operations/model-router.md]
contains_decisions: false
```

### agents/interaction-model.md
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
depends_on: [core/workflow.md, architecture/configuration.md]
referenced_by: []
contains_decisions: false
```

### quality/failure-mode.md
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
depends_on: [quality/error-handling.md, core/consistency-model.md, core/security-model.md]
referenced_by: [quality/testing-strategy.md, quality/error-handling.md]
contains_decisions: false
```

---

## Development Documents

### quality/testing-strategy.md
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
depends_on: [core/workflow.md, agents/agent-model.md]
referenced_by: [vision/roadmap.md]
contains_decisions: false
```

### architecture/project-structure.md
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
depends_on: [architecture/architecture.md, architecture/configuration.md]
referenced_by: []
contains_decisions: false
```

---

## Planning Documents

### vision/roadmap.md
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
depends_on: [vision/vision.md, architecture/architecture.md]
referenced_by: [quality/testing-strategy.md]
contains_decisions: false
```

### vision/future-directions.md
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
depends_on: [vision/roadmap.md, core/scheduler.md, core/consistency-model.md]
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
depends_on: [architecture/architecture.md]
referenced_by: [core/event-system.md]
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
depends_on: [architecture/architecture.md, adr/0001-event-driven-runtime.md]
referenced_by: [agents/agent-model.md]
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
depends_on: [core/consistency-model.md, operations/semantic-indexing.md]
referenced_by: [core/consistency-model.md]
contains_decisions: true
```

---

## Reading Paths

### Required Reading (New Developer)
```
glossary.md
  → vision/vision.md
  → vision/roadmap.md
  → architecture/architecture.md
  → operations/self-contained.md
  → agents/agent-model.md
  → core/security-model.md
  → quality/coding-restriction.md
  → core/workflow.md
  → core/task-system.md
  → operations/project-manager.md
  → core/event-system.md
```

### System Design (Architect)
```
vision/vision.md
  → architecture/architecture.md
  → core/consistency-model.md
  → agents/memory-model.md
  → operations/semantic-indexing.md
  → core/scheduler.md
  → operations/knowledge-compression.md
```

### Implementation (Phase 1)
```
architecture/architecture.md
  → architecture/project-structure.md
  → core/task-system.md
  → core/event-system.md
  → agents/agent-model.md
  → core/repository-model.md
  → core/security-model.md
  → quality/coding-restriction.md
  → core/workflow.md
  → operations/project-manager.md
  → architecture/configuration.md
  → quality/error-handling.md
  → quality/testing-strategy.md
```

### Operations
```
architecture/configuration.md
  → quality/error-handling.md
  → quality/failure-mode.md
  → operations/observability.md
  → operations/self-contained.md
  → core/security-model.md
```

### Decision Records
```
adr/0001-event-driven-runtime.md
  → adr/0002-actor-model.md
  → adr/0003-semantic-locking.md
```
