---
title: Documentation Index
description: AI-friendly manifest of all documentation. Machine-parseable metadata for every document in the koteli system.
---

# Documentation Index

Status: **Current manifest of mixed Current, Experimental, and Future
documents** as of 2026-09-22. An entry lists what a document discusses; it does
not by itself claim that every listed concept is implemented.

> **⚠️ Many documents describe aspirational features not yet implemented.**
> See [`dev/gaps.md`](../dev/gaps.md) for an accurate status of every component.
> Cross-reference with the "Notable Absences" section in `architecture/architecture.md`
> and `glossary.md` entries marked "(Design / not yet implemented)".

This index provides structured metadata for every document in the koteli system. Each entry includes the document's purpose, key concepts defined, cross-references to related documents, and practical usage guidance.

## Directory Structure

Documents are organized into category directories by concern:

| Directory | Contents |
|-----------|----------|
| `vision/` | Philosophy, roadmap, future directions |
| `architecture/` | System structure, crate layout, configuration, chat compaction |
| `core/` | Runtime components: tasks, scheduler, events, repository, security, consistency, workflow |
| `mcp/` | Protocol layer: tools, resources, sampling, MCP server architecture |
| `agents/` | Agent model, memory model, interaction surfaces |
| `quality/` | Testing, error handling, failure modes, coding restrictions |
| `operations/` | Observability, model routing, knowledge compression, semantic indexing, project management |
| `migrations/` | Breaking API and behavior migration guides |
| `plans/` | Point-in-time plans (historical once complete) |
| `semantic/` | Future Semantic World design (ADR-0010): world state, context compiler, evidence, memory |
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
  - Single-process daemon (kotelid) with TCP + HTTP
  - Event bus architecture (Tokio broadcast)
  - Stateless consumer clients (CLI, TUI, GUI)
  - Typed DaemonClient with complete endpoint discovery and strict protocol errors
  - Crate dependency layers (shared → core/protocol → adapters → application/apps)
depends_on: [vision/vision.md]
referenced_by: [core/event-system.md, core/scheduler.md, architecture/project-structure.md, architecture/configuration.md, agents/interaction-model.md]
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
  - Observation events versus authoritative runtime state
  - Bounded volatile event journal and monotonic cursors
  - In-process filters and daemon subscription filters
  - Replay, lag recovery, and explicit terminal gaps
  - Protocol compatibility and future durable streams
depends_on: [architecture/architecture.md]
referenced_by: [agents/agent-model.md, core/scheduler.md, core/workflow.md, operations/observability.md]
contains_decisions: false
```

### mcp/architecture.md
```yaml
title: MCP Architecture
task_type: concept
priority: required
reading_order: 5
concepts:
  - MCP as protocol layer for distributed AI cluster
  - Node model (NodeId, rank, capabilities, MCP server+client)
  - Rank invariant (child.rank < parent.rank)
  - Signed capability grants from parent
  - A2A direct peer communication
  - Escalation protocol (child → parent on insufficient permission)
  - Log Store (append-only, agent context via log query)
  - Log-driven context assembly (replaces build_system_prompt)
  - Brain → SamplingBackend refactoring
  - Three complementary layers: MCP, Event Bus, Log Store
depends_on: [architecture/architecture.md, agents/agent-model.md, core/event-system.md]
referenced_by: [agents/agent-model.md, core/event-system.md, core/workflow.md, architecture/project-structure.md]
contains_decisions: false
```

### core/task-system.md
```yaml
title: Task System
task_type: reference
priority: required
reading_order: 4
concepts:
  - Current Task fields and typed state transitions
  - Dependency DAG validation, release, and failure cascade
  - Priority and deterministic scheduler ordering
  - Token, request, duration, deadline, and retry budgets
  - RuntimeHandle single-writer ownership and bounded persistence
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
  - What exists: the MemoryStore trait, and structural memory as the code graph
  - Design superseded by semantic memory (ADR-0010)
  - Anti-patterns carried over
depends_on: [semantic/semantic-memory.md, adr/0010-semantic-world-direction.md, operations/semantic-indexing.md]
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
  - Per-worker overlay and optimistic original-content hashes
  - Exact materialized-workspace validation and proposed-byte hash binding
  - Failure-atomic filesystem commit and explicit interrupted residue
  - Current snapshot limitations
  - Future semantic locking, MVCC, rebase, and distributed transactions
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
  - Current Repository port
  - Workspace, in-memory, and filesystem adapters
  - Change proposal and optimistic hash contracts
  - Failure-atomic multi-file transactions and interrupted residue
  - Snapshot, rollback, capability, and durability limitations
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
  - koteli.toml config file format (12 sections)
  - Environment variables (13 variables)
  - CLI flags and commands
  - Startup validation
depends_on: [architecture/architecture.md]
referenced_by: [architecture/project-structure.md]
contains_decisions: false
```

### architecture/smart-compaction.md
```yaml
title: Chat Compaction Architecture
task_type: architecture
priority: recommended
reading_order: 7
concepts:
  - Manual and automatic whole-turn compaction
  - LLM summary and structured local fallback
  - Shrink validation and queued-turn retention
  - Versioned transactional compaction archives
  - Removed CCR and smart-pipeline prototypes
depends_on: [agents/conversational-agent.md, operations/knowledge-compression.md]
referenced_by: [README.md, operations/knowledge-compression.md]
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
  - BinaryHeap ready queue and deterministic tie-breaking
  - DAG validation and dependency release
  - Dynamic priority aging
  - One global concurrency limit
  - Runtime-owned dispatch and terminal dependency cascade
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
  - Application-level tool and repository authorization
  - Canonical project path and symlink/reparse boundaries
  - Command and shell policy
  - Exact validation/commit binding
  - Trust assumptions, secret/network limits, and no OS sandbox
  - Daemon client authentication with a per-start token
depends_on: [agents/agent-model.md, core/repository-model.md, adr/0009-authenticated-daemon-clients.md]
referenced_by: [architecture/configuration.md, quality/failure-mode.md, adr/0009-authenticated-daemon-clients.md]
contains_decisions: false
```

### core/web-tools.md
```yaml
title: Web Tools
task_type: reference
priority: optional
reading_order: 5
concepts:
  - web_search backends and provider selection
  - web_fetch content cleaning, output formats, paging, and response cache
  - web permission gating
  - SSRF guard, DNS pinning, and redirect bounds
  - Untrusted third-party content handling
depends_on: [core/security-model.md, agents/conversational-agent.md]
referenced_by: [agents/conversational-agent.md]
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
  - Scoped offline operation with mock provider and in-memory repository
  - Build, runtime, state, and external-tool requirements
  - Windows local verification and Linux/macOS CI scope
  - Platform-specific adapters and guards
  - Isolated deterministic tests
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
  - Syntactic Rust code graph (tree-sitter definitions and call sites)
  - Daemon-owned in-memory index refreshed by file stamp
  - Chat tools find_symbol, find_references, call_graph
  - Edge provenance and name-only summaries
  - Untrusted-source bounds and the six production prerequisites
  - Future resolved edges, impact analysis, and persistence
depends_on: [architecture/architecture.md, adr/0007-syntactic-code-graph.md]
referenced_by: [operations/knowledge-compression.md, agents/memory-model.md, core/consistency-model.md, agents/conversational-agent.md, architecture/project-structure.md, adr/0007-syntactic-code-graph.md]
contains_decisions: false
```

### operations/node-graph.md
```yaml
title: Node Graph
task_type: concept
priority: required
reading_order: 4
concepts:
  - Agent-node observation events
  - Bounded TUI-owned accumulated graph
  - Task filtering, selection, and expanded details
  - Future Web and GUI graph renderers
depends_on: [vision/vision.md, agents/agent-model.md]
referenced_by: [vision/vision.md, vision/roadmap.md]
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
  - Task and agent context assembly, not chat slash-command compaction
  - Dependency pruning rules
  - Graph reduction to minimal relevant subgraph
  - Summarization vs full content decision
  - Relevance scoring (0.0-1.0 with token budget enforcement)
  - Compression ratios per memory layer
  - Context assembly flow
depends_on: [agents/memory-model.md, operations/semantic-indexing.md]
referenced_by: [core/workflow.md, operations/model-router.md, architecture/smart-compaction.md]
contains_decisions: false
```

### agents/interaction-model.md
```yaml
title: Interaction Model
task_type: reference
priority: required
reading_order: 6
concepts:
  - Daemon + client topology (kotelid ↔ CLI/TUI/GUI)
  - TCP IPC protocol (length-prefixed JSON frames)
  - Project → user-wide → default endpoint discovery
  - Disconnect checkpoints and snapshot-resync gap recovery
  - CLI commands (task, agent, chat, start, status, dashboard, trace, log, config, metrics)
  - TUI terminal dashboard (Ratatui)
  - HTTP REST API + SSE event stream + SPA dashboard
  - Client authentication (TCP `authenticate`, HTTP login link and session cookie)
depends_on: [architecture/architecture.md, architecture/configuration.md, adr/0009-authenticated-daemon-clients.md]
referenced_by: [adr/0009-authenticated-daemon-clients.md]
contains_decisions: false
```

### agents/conversational-agent.md
```yaml
title: Conversational Agent
task_type: concept
priority: required
reading_order: 4
concepts:
  - Conversational agent (interactive LLM REPL with tool-use)
  - Tool trait hierarchy (ToolDef, ToolCall, ToolResult)
  - ChatEvent stream (Token, ToolCallMade, ToolSuccess, ToolError, ConfirmRequest, Done)
  - Permission-composed tools (search_files, grep_code, read_file, find_symbol, find_references, call_graph, write_file, structured run_command, web_search, web_fetch, run_coding_task)
  - Provider-agnostic tool calling (Anthropic tool_use, Gemini functionCall, OpenAI tool_calls)
  - Safety: authorization before confirmation, canonical project paths
  - Isolated overlay validation for child coding tasks (not an OS sandbox)
  - Chat delegation of coding tasks to the task pipeline (run_coding_task)
  - Visibility levels (collapsed/expanded per UI layer)
  - CLI REPL, TUI chat mode, GUI chat (planned)
depends_on: [agents/agent-model.md, architecture/architecture.md, operations/semantic-indexing.md]
referenced_by: [core/workflow.md, adr/0004-conversational-agent.md, adr/0006-chat-delegates-coding-tasks.md, adr/0007-syntactic-code-graph.md, operations/semantic-indexing.md]
contains_decisions: false
```

### agents/worker-agent.md
```yaml
title: Worker Agent
task_type: concept
priority: required
reading_order: 4
concepts:
  - CodeWorkerAgent file-scoped execution pipeline
  - Immutable validated WorkerContext
  - CodeBehaviorFactory and ApplicationBehaviorFactory ownership
  - Shared tool loop
  - Repository-backed worker tools
  - Task writable-scope enforcement
  - Reliable coordinator child lifecycle
  - Code map of callers and callees projected from the code graph
depends_on: [agents/conversational-agent.md, core/workflow.md, core/security-model.md, adr/0008-graph-projected-worker-context.md]
referenced_by: [dev/tasks.md, adr/0008-graph-projected-worker-context.md]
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

## Semantic World Design

The Future architectural direction accepted by ADR-0010. Every page is labelled
Future or Partial; the Current runtime is described by the sections above.

### semantic/overview.md
```yaml
title: Semantic architecture overview
task_type: design
priority: recommended
reading_order: 1
status: Future
concepts:
  - Principle
  - Recommended Reading Order
  - Relationship
  - Architecture
depends_on: [semantic/semantic-world.md, semantic/context-compiler.md, architecture/architecture.md, adr/0010-semantic-world-direction.md, vision/roadmap.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/semantic-world.md
```yaml
title: Semantic World
task_type: design
priority: recommended
reading_order: 2
status: Future
concepts:
  - Core Model
  - Goals
  - Non-Goals
  - Semantic State
  - Evidence
depends_on: [semantic/overview.md, semantic/semantic-block.md, semantic/entity-model.md, semantic/world-state.md, semantic/cognitive-state.md, semantic/context-compiler.md, semantic/semantic-consistency.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/semantic-block.md
```yaml
title: Semantic Block
task_type: design
priority: recommended
reading_order: 3
status: Future
concepts:
  - Conceptual Structure
  - Initial Block Types
  - Content vs Meaning
  - Provenance
  - Scope
depends_on: [semantic/semantic-world.md, semantic/entity-model.md, semantic/semantic-memory.md, semantic/evidence-graph.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/entity-model.md
```yaml
title: Entity Model
task_type: design
priority: recommended
reading_order: 4
status: Future
concepts:
  - Structure
  - Initial Entity Types
  - Identity
  - State
  - Requirements and Constraints
depends_on: [semantic/semantic-world.md, semantic/semantic-block.md, semantic/context-compiler.md, operations/semantic-indexing.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/world-state.md
```yaml
title: World State
task_type: design
priority: recommended
reading_order: 5
status: Future
concepts:
  - Authority
  - Versioning
  - Observation
  - Staleness
  - Impact Analysis
depends_on: [semantic/semantic-world.md, semantic/cognitive-state.md, semantic/cognitive-transaction.md, semantic/semantic-consistency.md, core/task-system.md, core/repository-model.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/cognitive-state.md
```yaml
title: Cognitive State
task_type: design
priority: recommended
reading_order: 6
status: Future
concepts:
  - Core Distinction
  - Components
  - Epistemic Discipline
  - Cognitive Integrity
  - Lifecycle
depends_on: [semantic/world-state.md, semantic/semantic-agent.md, semantic/state-model.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/context-compiler.md
```yaml
title: Context Compiler
task_type: design
priority: recommended
reading_order: 7
status: Partial
concepts:
  - Inputs
  - Output
  - Projection
  - Context Selection
  - Conversation
depends_on: [semantic/semantic-world.md, semantic/semantic-block.md, semantic/cognitive-state.md, semantic/semantic-memory.md, adr/0008-graph-projected-worker-context.md, architecture/smart-compaction.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/interaction-routing.md
```yaml
title: Interaction Routing
task_type: design
priority: recommended
reading_order: 8
status: Future
concepts:
  - Principle
  - Interaction Classes
  - Scope
  - Simple vs Complex
  - Task Injection
depends_on: [semantic/semantic-world.md, semantic/state-model.md, semantic/cognitive-transaction.md, agents/interaction-model.md, adr/0006-chat-delegates-coding-tasks.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/state-model.md
```yaml
title: State Model
task_type: design
priority: recommended
reading_order: 9
status: Future
concepts:
  - Layers
  - World
  - Task
  - Cognitive
  - Interaction
depends_on: [semantic/world-state.md, semantic/cognitive-state.md, semantic/interaction-routing.md, core/task-system.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/semantic-consistency.md
```yaml
title: Semantic Consistency
task_type: design
priority: recommended
reading_order: 10
status: Future
concepts:
  - Single Authority
  - Versioned State
  - Optimistic Cognitive Consistency
  - Semantic Consistency
  - Conflict
depends_on: [semantic/world-state.md, semantic/cognitive-transaction.md, core/consistency-model.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/cognitive-transaction.md
```yaml
title: Cognitive Transaction
task_type: design
priority: recommended
reading_order: 11
status: Future
concepts:
  - Model
  - Optimistic Cognition
  - Preconditions
  - World Mutation
  - Outcomes
depends_on: [semantic/semantic-consistency.md, semantic/world-state.md, semantic/causal-graph.md, core/workflow.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/evidence-graph.md
```yaml
title: Evidence Graph
task_type: design
priority: recommended
reading_order: 12
status: Future
concepts:
  - Model
  - Evidence Types
  - Verification
  - Adversarial Verification
  - Unknown
depends_on: [semantic/verification-model.md, semantic/semantic-block.md, semantic/causal-graph.md, core/workflow.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/causal-graph.md
```yaml
title: Causal Graph
task_type: design
priority: recommended
reading_order: 13
status: Future
concepts:
  - Nodes
  - Edges
  - Use Cases
  - Interruption
depends_on: [semantic/evidence-graph.md, semantic/cognitive-transaction.md, core/event-system.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/semantic-agent.md
```yaml
title: Semantic Agent
task_type: design
priority: recommended
reading_order: 14
status: Future
concepts:
  - Boundary
  - Agent Output
  - Capability
  - Handoff
  - Agent model extension
depends_on: [semantic/cognitive-state.md, semantic/verification-model.md, semantic/context-compiler.md, agents/agent-model.md, core/security-model.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/verification-model.md
```yaml
title: Verification Model
task_type: design
priority: recommended
reading_order: 15
status: Future
concepts:
  - Principle
  - Verification Paths
  - Independent Verification
  - Prover / Falsifier
  - Result States
depends_on: [semantic/evidence-graph.md, semantic/semantic-agent.md, core/workflow.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

### semantic/semantic-memory.md
```yaml
title: Semantic Memory
task_type: design
priority: recommended
reading_order: 16
status: Future
concepts:
  - Memory Is Not Context
  - Stored Objects
  - Retrieval
  - Consolidation
  - Memory architecture
depends_on: [semantic/semantic-block.md, semantic/context-compiler.md, agents/memory-model.md, adr/0010-semantic-world-direction.md]
referenced_by: [architecture/architecture.md, adr/0010-semantic-world-direction.md]
contains_decisions: false
```

## Development Documents

### quality/testing-strategy.md
```yaml
title: Testing Strategy
task_type: howto
priority: required
reading_order: 7
concepts:
  - Deterministic unit and integration tests
  - Test-only sampling fakes and local protocol fixtures
  - Compatibility, persistence, and boundary suites
  - Change-based coverage policy
  - Current CI and refactor verification gates
depends_on: [core/workflow.md, agents/agent-model.md]
referenced_by: [vision/roadmap.md]
contains_decisions: false
```

### document-manifest.md
```yaml
title: Document Manifest
task_type: howto
priority: required
reading_order: 1
concepts:
  - Doc placement and one-file rule
  - Required frontmatter and Status headers
  - Per-kind section checklists
  - Minimal-context rules for LLM consumption
depends_on: []
referenced_by: [AGENTS.md, README.md]
contains_decisions: false
```

### quality/phase-12-performance-baseline.md
```yaml
title: Phase 12 Performance and Release Baseline
task_type: verification
priority: required
reading_order: 8
concepts:
  - Paired baseline/current Criterion results and accepted persistence costs
  - Release binary-size and retained-process-memory comparisons
  - Line, function, and region coverage comparison
  - Reproduction commands and Windows branch-exporter limitation
depends_on: [quality/testing-strategy.md, migrations/phase-12-compatibility-release.md]
referenced_by: [README.md, quality/testing-strategy.md, migrations/phase-12-compatibility-release.md]
contains_decisions: false
```

### generated/phase-0-12-performance-evidence.json
```yaml
title: Phase 0/12 Machine-Readable Performance Evidence
task_type: generated-reference
priority: required
reading_order: 9
concepts:
  - Benchmark point estimates
  - Release binary sizes and daemon memory medians
  - Package/source counts and stable coverage totals
depends_on: [quality/phase-12-performance-baseline.md]
referenced_by: [quality/phase-12-performance-baseline.md]
contains_decisions: false
```

### generated/phase-0-baseline-harness.patch
```yaml
title: Phase 0 Baseline Benchmark Adapter
task_type: generated-reference
priority: required
reading_order: 10
concepts:
  - Reproducible Criterion manifest additions for the baseline commit
  - TUI library seam for baseline-only benchmark compilation
depends_on: [quality/phase-12-performance-baseline.md]
referenced_by: [quality/phase-12-performance-baseline.md]
contains_decisions: false
```

### architecture/project-structure.md
```yaml
title: Project Structure
task_type: reference
priority: required
reading_order: 3
concepts:
  - Enforced workspace dependency graph
  - Protocol and application package ownership
  - Core ports and infrastructure adapters
  - Executable composition boundaries
  - Pure semantic crate with a single application consumer
depends_on: [architecture/architecture.md]
referenced_by: [migrations/phase-12-compatibility-release.md]
contains_decisions: true
```

### generated/crate-dependencies.md
```yaml
title: Workspace Crate Dependencies
task_type: generated-reference
priority: required
reading_order: 3
concepts:
  - Direct workspace dependencies from cargo metadata
  - Complete package dependency diagram
  - Semantic crate consumed only by application
depends_on: [architecture/project-structure.md]
referenced_by: [architecture/project-structure.md]
contains_decisions: false
generated_by: scripts/generate_dependency_graph.py
```

### migrations/phase-12-compatibility-release.md
```yaml
title: Phase 12 Compatibility Release Migration
task_type: migration
priority: required
reading_order: 9
concepts:
  - Consolidated Rust path and runtime-handle migration
  - Exact-workspace validation API
  - Protocol and endpoint schema compatibility
  - Mock-default strict configuration
  - Versioned TUI session migration and downgrade warning
depends_on: [architecture/project-structure.md, architecture/configuration.md]
referenced_by: [README.md, architecture/project-structure.md]
contains_decisions: true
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
  - Five product phases with explicit Current, Partial, and Future labels
  - Current foundation and partial chat-first/TUI graph work
  - Future general tools and advanced orchestration
  - Package-refactor progress and remaining release evidence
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

### plans/2026-07-26-bash-tool-completion.md
```yaml
title: 'Plan: Complete Bash Tool + Add Webfetch'
task_type: plan
priority: optional
reading_order: 10
concepts:
  - Bash output limits, process groups, background execution
  - Streaming tool output dispatch
  - WebFetch tool proposal
depends_on: [agents/worker-agent.md, core/workflow.md]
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

### adr/0004-conversational-agent.md
```yaml
title: ADR-0004 Conversational Agent
task_type: decision
priority: required
reading_order: 4
status: Accepted (Phase 2)
concepts:
  - Decision: Build conversational agent with tool-use instead of extending task pipeline
  - Rationale: Interactive REPL, full provider compatibility, confirmation-first safety
  - Consequences: CLI/TUI/GUI chat modes, undo backups, conversation memory management
depends_on: [agents/conversational-agent.md, architecture/architecture.md]
referenced_by: [agents/conversational-agent.md]
contains_decisions: true
```

### adr/0005-daemon-owned-agent-loop.md
```yaml
title: ADR-0005 Daemon-Owned Agent Loop
task_type: decision
priority: required
reading_order: 5
status: Accepted
concepts:
  - Decision: Run the conversational agent loop and its tools inside the daemon
  - Rationale: One owner of tool execution; turns survive the client that started them
  - Consequences: Serializable ChatAgentEvent, confirmations parked by id with an expiry
depends_on: [adr/0004-conversational-agent.md, agents/conversational-agent.md]
referenced_by: [adr/0004-conversational-agent.md, adr/0006-chat-delegates-coding-tasks.md]
contains_decisions: true
```

### adr/0006-chat-delegates-coding-tasks.md
```yaml
title: ADR-0006 Chat Turns Delegate Coding Tasks
task_type: decision
priority: required
reading_order: 6
status: Accepted
concepts:
  - Decision: Daemon chat turns hand coding work to the task pipeline through run_coding_task
  - Rationale: One in-process implementation for every client; outcomes from the reliable runtime snapshot
  - Consequences: Staged targets refused, delegation budget, cancel on interrupt, a landed delegation pins the turn
depends_on: [adr/0005-daemon-owned-agent-loop.md, agents/conversational-agent.md, core/workflow.md]
referenced_by: [agents/conversational-agent.md, vision/roadmap.md, adr/0007-syntactic-code-graph.md]
contains_decisions: true
```

### adr/0007-syntactic-code-graph.md
```yaml
title: ADR-0007 A Syntactic Code Graph for Chat Turns
task_type: decision
priority: required
reading_order: 7
status: Accepted
concepts:
  - Decision: A daemon-owned tree-sitter index of Rust code behind three read-only chat tools
  - Rationale: Deterministic, dependency-free navigation; provenance keeps answers honest
  - Consequences: koteli-semantic leaves quarantine, name-only method calls summarized, no persistence
depends_on: [operations/semantic-indexing.md, agents/conversational-agent.md, architecture/project-structure.md]
referenced_by: [operations/semantic-indexing.md, architecture/project-structure.md, vision/roadmap.md, adr/0008-graph-projected-worker-context.md]
contains_decisions: true
```

### adr/0008-graph-projected-worker-context.md
```yaml
title: ADR-0008 Graph-Projected Context for Task Workers
task_type: decision
priority: required
reading_order: 8
status: Accepted
concepts:
  - Decision: Task workers receive a bounded code map of their files' callers and callees
  - Rationale: Deterministic retrieval belongs to the system; provenance travels with each edge
  - Consequences: Worker creation waits at most 1 s for the index, map reflects disk not the worker's overlay, Rust only
depends_on: [adr/0007-syntactic-code-graph.md, agents/worker-agent.md, operations/semantic-indexing.md]
referenced_by: [agents/worker-agent.md, adr/0007-syntactic-code-graph.md]
contains_decisions: true
```

### adr/0009-authenticated-daemon-clients.md
```yaml
title: ADR-0009 Authenticated Daemon Clients
task_type: decision
priority: required
reading_order: 9
status: Accepted
concepts:
  - Decision: A per-start client token in ~/.koteli/auth/<tcp-port>.token, required on every TCP connection and HTTP request
  - Rationale: The user's filesystem permissions become the daemon's trust boundary; one check per connection
  - Consequences: Older clients are refused, dashboard sessions end on restart, same-user processes stay trusted
depends_on: [core/security-model.md, agents/interaction-model.md, adr/0005-daemon-owned-agent-loop.md, adr/0006-chat-delegates-coding-tasks.md]
referenced_by: [core/security-model.md, agents/interaction-model.md, adr/0005-daemon-owned-agent-loop.md, adr/0006-chat-delegates-coding-tasks.md]
contains_decisions: true
```

### adr/0010-semantic-world-direction.md
```yaml
title: ADR-0010 Semantic World as the Architectural Direction
task_type: decision
priority: required
reading_order: 10
status: Accepted
concepts:
  - Decision: Context becomes a projection of structured, versioned world state; the runtime stays the authority
  - Decision: Existing runtime is the substrate; old pages absorb improvements; docs/semantic holds the design
  - Decision: Semantic memory supersedes the memory hierarchy design
  - Open questions: semantic state write granularity, first-action judgment
depends_on: [semantic/overview.md, architecture/architecture.md, agents/memory-model.md, vision/roadmap.md, adr/0007-syntactic-code-graph.md, adr/0008-graph-projected-worker-context.md]
referenced_by: [architecture/architecture.md, agents/memory-model.md, agents/agent-model.md, core/consistency-model.md, vision/roadmap.md, semantic/overview.md]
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
  → agents/conversational-agent.md
  → core/security-model.md
  → quality/coding-restriction.md
  → core/workflow.md
  → mcp/architecture.md
  → core/task-system.md
  → operations/project-manager.md
  → core/event-system.md
```

### System Design (Architect)
```
vision/vision.md
  → architecture/architecture.md
  → mcp/architecture.md
  → core/consistency-model.md
  → agents/memory-model.md
  → operations/semantic-indexing.md
  → core/scheduler.md
  → operations/knowledge-compression.md
  → architecture/smart-compaction.md
```

### Semantic World (Future direction)
```
adr/0010-semantic-world-direction.md
  → semantic/overview.md
  → semantic/semantic-world.md
  → semantic/context-compiler.md
  → semantic/world-state.md
  → semantic/cognitive-transaction.md
  → semantic/evidence-graph.md
  → semantic/semantic-memory.md
  → vision/roadmap.md
```

### Implementation (Phase 1-2)
```
architecture/architecture.md
  → architecture/project-structure.md
  → core/task-system.md
  → core/event-system.md
  → mcp/architecture.md
  → agents/agent-model.md
  → agents/conversational-agent.md
  → agents/worker-agent.md
  → adr/0008-graph-projected-worker-context.md
  → core/repository-model.md
  → core/security-model.md
  → quality/coding-restriction.md
  → core/workflow.md
  → operations/project-manager.md
  → architecture/configuration.md
  → quality/error-handling.md
  → quality/testing-strategy.md
```

### Conversational Agent Implementation (Phase 2)
```
agents/conversational-agent.md
  → adr/0004-conversational-agent.md
  → adr/0005-daemon-owned-agent-loop.md
  → adr/0006-chat-delegates-coding-tasks.md
  → adr/0007-syntactic-code-graph.md
  → agents/agent-model.md
  → core/workflow.md
  → architecture/architecture.md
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

## Related documents

- [Document Manifest](document-manifest.md)
- [Glossary](glossary.md)
- [Architecture](architecture/architecture.md)
