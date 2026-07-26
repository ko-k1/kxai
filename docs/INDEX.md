---
title: Documentation Index
description: AI-friendly manifest of all documentation. Machine-parseable metadata for every document in the kxai system.
---

# Documentation Index

Status: **Current manifest of mixed Current, Experimental, and Future
documents** as of 2026-07-26. An entry lists what a document discusses; it does
not by itself claim that every listed concept is implemented.

> **⚠️ Many documents describe aspirational features not yet implemented.**
> See [`dev/gaps.md`](../dev/gaps.md) for an accurate status of every component.
> Cross-reference with the "Notable Absences" section in `architecture/architecture.md`
> and `glossary.md` entries marked "(Design / not yet implemented)".

This index provides structured metadata for every document in the kxai system. Each entry includes the document's purpose, key concepts defined, cross-references to related documents, and practical usage guidance.

## Directory Structure

Documents are organized into category directories by concern:

| Directory | Contents |
|-----------|----------|
| `vision/` | Philosophy, roadmap, future directions |
| `architecture/` | System structure, crate layout, configuration, chat compaction |
| `core/` | Runtime components: tasks, scheduler, events, repository, security, consistency, workflow |
| `mcp/` | Protocol layer: tools, resources, sampling, MCP server architecture |
| `agents/` | Agent model, memory hierarchy, interaction surfaces |
| `quality/` | Testing, error handling, failure modes, coding restrictions |
| `operations/` | Observability, model routing, knowledge compression, semantic indexing, project management |
| `migrations/` | Breaking API and behavior migration guides |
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
  - Single-process daemon (kxaid) with TCP + HTTP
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
  - kxai.toml config file format (12 sections)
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
  - Experimental non-publishable workspace crate
  - Real in-memory graph and symbol-table contracts
  - Explicit NotImplemented parser, index, query, and cache errors
  - No production consumers
  - Future parsing, impact analysis, and persistence
depends_on: [architecture/architecture.md]
referenced_by: [operations/knowledge-compression.md, agents/memory-model.md, core/consistency-model.md]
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
  - Daemon + client topology (kxaid ↔ CLI/TUI/GUI)
  - TCP IPC protocol (length-prefixed JSON frames)
  - Project → user-wide → default endpoint discovery
  - Disconnect checkpoints and snapshot-resync gap recovery
  - CLI commands (task, agent, chat, start, status, trace, log, config, metrics)
  - TUI terminal dashboard (Ratatui)
  - HTTP REST API + SSE event stream + SPA dashboard
depends_on: [architecture/architecture.md, architecture/configuration.md]
referenced_by: []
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
  - Permission-composed tools (search_files, grep_code, read_file, write_file, structured run_command, run_agent_task)
  - Provider-agnostic tool calling (Anthropic tool_use, Gemini functionCall, OpenAI tool_calls)
  - Safety: authorization before confirmation, canonical project paths
  - Isolated overlay validation for child coding tasks (not an OS sandbox)
  - Visibility levels (collapsed/expanded per UI layer)
  - CLI REPL, TUI chat mode, GUI chat (planned)
depends_on: [agents/agent-model.md, architecture/architecture.md]
referenced_by: [core/workflow.md, adr/0004-conversational-agent.md]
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
depends_on: [agents/conversational-agent.md, core/workflow.md, core/security-model.md]
referenced_by: [dev/tasks.md, migrations/phase-6-agent-behaviors.md]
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
  - Deterministic unit and integration tests
  - Test-only sampling fakes and local protocol fixtures
  - Compatibility, persistence, and boundary suites
  - Change-based coverage policy
  - Current CI and refactor verification gates
depends_on: [core/workflow.md, agents/agent-model.md]
referenced_by: [vision/roadmap.md]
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
  - Experimental semantic crate quarantine
depends_on: [architecture/architecture.md]
referenced_by: [migrations/phase-3-package-skeleton.md, migrations/phase-4-protocol-decomposition.md, migrations/phase-5-infrastructure-adapters.md, migrations/phase-6-agent-behaviors.md, migrations/phase-7-daemon-application.md, migrations/phase-8-typed-client-discovery.md, migrations/phase-9-cli-adapters.md, migrations/phase-10-tui-state-persistence.md, migrations/phase-11-gui-semantic-quarantine.md, migrations/phase-12-compatibility-release.md]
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
  - Experimental semantic crate isolation
depends_on: [architecture/project-structure.md]
referenced_by: [architecture/project-structure.md]
contains_decisions: false
generated_by: scripts/generate_dependency_graph.py
```

### migrations/phase-11-gui-semantic-quarantine.md
```yaml
title: Phase 11 GUI Isolation and Semantic Quarantine
task_type: migration
priority: required
reading_order: 10
concepts:
  - GPUI-independent GUI model, actions, reducer, and effects
  - Active complete-endpoint daemon gateway
  - Bounded event forwarding, history, and reasoning retention
  - Visible GUI connection and task-operation failures
  - Experimental non-publishable semantic workspace contracts
  - Explicit NotImplemented analysis results and production isolation
depends_on: [architecture/architecture.md, architecture/project-structure.md, migrations/phase-10-tui-state-persistence.md]
referenced_by: [README.md]
contains_decisions: true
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
depends_on: [architecture/project-structure.md, architecture/configuration.md, migrations/phase-11-gui-semantic-quarantine.md]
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

### migrations/phase-2-workspace-security.md
```yaml
title: Phase 2 Workspace and Security Migration
task_type: migration
priority: required
reading_order: 1
concepts:
  - Repository, validation, and workflow core port moves
  - WorkspaceView and required optimistic hashes
  - ValidationStatus::Skipped
  - ToolPermissions::execute
  - Structured run_command
  - Project-relative search output
  - Interrupted transaction startup errors
depends_on: [core/repository-model.md, core/workflow.md, core/security-model.md]
referenced_by: [agents/conversational-agent.md]
contains_decisions: true
```

### migrations/phase-3-package-skeleton.md
```yaml
title: Phase 3 Package Skeleton Migration
task_type: migration
priority: required
reading_order: 2
concepts:
  - kxai-protocol frame and RpcMethod ownership
  - kxai-application composition ownership
  - Provider-neutral model ports in core
  - Agent and infrastructure dependency inversions removed
  - Cargo metadata dependency enforcement
depends_on: [architecture/architecture.md, architecture/project-structure.md]
referenced_by: [README.md]
contains_decisions: true
```

### migrations/phase-4-protocol-decomposition.md
```yaml
title: Phase 4 Protocol Decomposition Migration
task_type: migration
priority: required
reading_order: 3
concepts:
  - Focused canonical kxai-protocol DTO modules
  - Legacy version 0 and current version 1 envelope compatibility
  - Stable optional response error codes
  - Core-owned conversation model and application boundary conversions
  - Secret-bearing status and profile field removal
  - Protocol compatibility fixtures
depends_on: [architecture/architecture.md, architecture/project-structure.md, migrations/phase-3-package-skeleton.md]
referenced_by: [README.md]
contains_decisions: true
```

### migrations/phase-5-infrastructure-adapters.md
```yaml
title: Phase 5 Infrastructure Adapter Migration
task_type: migration
priority: required
reading_order: 4
concepts:
  - Canonical model, repository, tools, process, and test-support layout
  - Production behavior-based type renames
  - Subprocess and provider response limits
  - Honest baseline validation status
  - Provider DTO privacy and secret redaction
  - Repository/provider/process fault coverage
depends_on: [architecture/architecture.md, architecture/project-structure.md, migrations/phase-4-protocol-decomposition.md]
referenced_by: [README.md]
contains_decisions: true
```

### migrations/phase-6-agent-behaviors.md
```yaml
title: Phase 6 Agent Behavior Migration
task_type: migration
priority: required
reading_order: 5
concepts:
  - CodeWorkerAgent and CodeBehaviorFactory
  - Immutable validated WorkerContext and typed build failures
  - Application-owned profile, backend, health, and repository composition
  - Reliable runtime-snapshot coordinator reconciliation
  - Child cleanup and scheduler-capacity yielding
  - Worker context and tool resource limits
depends_on: [agents/worker-agent.md, architecture/architecture.md, architecture/project-structure.md, migrations/phase-5-infrastructure-adapters.md]
referenced_by: [README.md]
contains_decisions: true
```

### migrations/phase-7-daemon-application.md
```yaml
title: Phase 7 Daemon Application Migration
task_type: migration
priority: required
reading_order: 6
concepts:
  - DaemonApplication typed task, agent, chat, event, and status services
  - Application-owned daemon configuration and runtime bootstrap
  - Cursor replay, lag recovery, and explicit terminal gaps
  - TCP/HTTP conformance and structured errors
  - Owned graceful shutdown and conditional endpoint cleanup
depends_on: [architecture/architecture.md, architecture/configuration.md, architecture/project-structure.md, migrations/phase-6-agent-behaviors.md]
referenced_by: [README.md]
contains_decisions: true
```

### migrations/phase-8-typed-client-discovery.md
```yaml
title: Phase 8 Typed Client and Discovery Migration
task_type: migration
priority: required
reading_order: 7
concepts:
  - Complete DaemonEndpoint retention across every client socket
  - Deterministic project, user-wide, and default discovery
  - Atomic diagnostic endpoint records with legacy reads
  - Strict response/frame/ID/result protocol violations
  - Ordinary reconnect checkpoints versus post-gap snapshot resynchronization
depends_on: [architecture/architecture.md, architecture/project-structure.md, agents/interaction-model.md, migrations/phase-7-daemon-application.md]
referenced_by: [README.md]
contains_decisions: true
```

### migrations/phase-9-cli-adapters.md
```yaml
title: Phase 9 CLI Adapter Migration
task_type: migration
priority: required
reading_order: 8
concepts:
  - Local application and typed daemon gateway boundaries
  - Shared connected and self-contained task use case
  - Application-owned CLI and daemon config/bootstrap
  - Deterministic text, JSON, and NDJSON output contracts
  - Stable categorized CLI exit statuses and typed RPC error mapping
depends_on: [architecture/architecture.md, architecture/project-structure.md, agents/interaction-model.md, migrations/phase-8-typed-client-discovery.md]
referenced_by: [README.md]
contains_decisions: true
```

### migrations/phase-10-tui-state-persistence.md
```yaml
title: Phase 10 TUI State and Persistence Migration
task_type: migration
priority: required
reading_order: 9
concepts:
  - TUI Action, reducer, and Effect flow
  - Connection, task, chat, session, overlay, shell, and render state ownership
  - Bounded daemon, shell, chat event, and provider stream services
  - Render-only caches/geometry and immutable session/shell view snapshots
  - Versioned session index, message, and compaction archive formats
  - Transactional persistence and Windows startup recovery
  - Production compaction prototype removal
  - Breaking bounded sender, CompactionWrite, and theme-path migrations
depends_on: [architecture/architecture.md, architecture/project-structure.md, migrations/phase-9-cli-adapters.md]
referenced_by: [README.md]
contains_decisions: true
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
