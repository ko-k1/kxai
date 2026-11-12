---
title: Roadmap
tags: [roadmap, planning, phases, milestones, orchestration]
related: [../vision/vision.md, ../architecture/architecture.md, ../operations/node-graph.md]
glossary: [Roadmap, Phase, Chat-First, Node Graph, Orchestration]
priority: required
reading_order: 1
---

# Roadmap

Status: **Current — product roadmap with explicit implementation labels** as of
2026-11-12.

The numbered product phases on this page predate the separate
[package-by-package refactoring plan](../../.agents/plans/package-by-package-refactoring-plan.md);
their phase numbers are not interchangeable.

## Overview

The project follows a **docs-first, runtime-first, AI-last** approach. These
labels describe product scope, not release promises:

| Product phase | Status |
|---|---|
| Phase 0: Foundation | Current; refactor compatibility evidence complete |
| Phase 1: Chat-First | Done |
| Phase 2: Node Graph | Done; TUI, web, and GUI graphs per session from a daemon-owned graph; the GUI canvas is not exposed to screen readers |
| Phase 3: General Tools | Partial; web tools, data summaries/charts, writing recipes, image tools, and command tools; email and calendar are Future |
| Phase 4: Advanced Orchestration | Partial; adaptive orchestration slices, bounded recursive spawning, and review disputes; voting, persistent memory, and multi-user support are Future |
| Semantic World track (S1–S5) | Partial; only the syntactic code graph and the first Context Compiler projection are built |

## Refactoring status

- Runtime/scheduler correctness refactoring (refactor Phase 1) is implemented
  and green on the current Windows toolchain.
- Workspace/security refactoring (refactor Phase 2) is implemented and green.
- The target package skeleton (refactor Phase 3) is implemented with
  `koteli-protocol`, `koteli-application`, and CI dependency enforcement.
- Versioned shared/protocol decomposition (refactor Phase 4), cohesive
  infrastructure adapters (refactor Phase 5), and validated agent behavior
  decomposition (refactor Phase 6) are implemented. The concrete worker is
  now intentionally file-scoped as `CodeWorkerAgent`; application composition
  and provider resolution live outside `koteli-agents`.
- Daemon application ownership (refactor Phase 7), typed client/discovery
  (Phase 8), CLI adapters (Phase 9), TUI state/persistence (Phase 10), and GUI
  isolation/semantic quarantine (Phase 11) are implemented and verified on
  the recorded Windows checkpoints.
- Refactor Phase 0 fixtures/characterization and Phase 12 documentation,
  migration, performance, coverage, and compatibility evidence are complete
  for 0.1.0. See the
  [release evidence](../quality/phase-12-performance-baseline.md).

## Phase 0: Foundation (Implemented, verification closed)

**Goal:** Working single-process runtime with task system, event bus, agent lifecycle, and LLM integration.

### What Exists

- Core types: `Task`, `Event`, `AgentId`, `TaskId`, `SnapshotId`, `Message`
- Event bus with in-process publish/subscribe (Tokio broadcast channels)
- Event journal with cursors, replay, and explicit history gaps, kept on
  disk by `kotelid`
- Agent lifecycle (spawn, execute, complete, fail) via `CodeWorkerAgent` and
  multi-file `CoordinatorAgent`
- Scheduler with priority queue, concurrency limiting, DAG dependency tracking
- Repository abstraction (read/write/snapshot/commit/rollback)
- ContentStore + TreeStore + SnapshotStore (content-addressed blob storage)
- LLM backends: Anthropic, Gemini, OpenAI-compatible, and deterministic
  `OfflineBackend`, selected through provider configuration
- Conversational agent with tool-use (search, grep, read, write, run commands)
  and a syntactic Rust code graph (`find_symbol`, `find_references`,
  `call_graph`, `module_graph`;
  [ADR-0007](../adr/0007-syntactic-code-graph.md)), which also
  gives each task worker a code map of its files' callers and callees
  ([ADR-0008](../adr/0008-graph-projected-worker-context.md))
- CLI (`koteli-cli`), TUI (`koteli`), daemon (`kotelid`), and GUI agent-chat
  and task client for Windows and Linux (`koteli-gui`)
- HTTP REST API + SSE event stream + SPA dashboard
- TCP IPC protocol with typed method IDs and a neutral bounded
  length-prefixed JSON codec in `koteli-protocol`
- Application-level repository/path/process authorization; the one OS
  boundary is the optional OCI container for `bash`

## Phase 1: Chat-First UX (Done)

**Goal:** Make natural chat the primary interface. Task types are open-ended. AI decomposes intent.

### 1.1 Open Task Types
- [x] `TaskKind` enum replaced with `String` — any kind of task, defined at runtime
- [x] Remove code-specific assumptions from agent prompts and tools — generic prompt with opt-in Rust hint; `Cargo.toml` auto-inject and binary hint only for code targets
- [x] Add web tools: `web_search` and `web_fetch`, offered to chat turns
  granted `web`
- [x] Add `data_analyze` — `data_analyze { path, max_rows? }` summarizes CSV/JSON (counts, columns/keys, samples, numeric stats), bounded and read-gated

### 1.2 Chat as Default Entry Point
- [x] `koteli` without arguments opens chat session
- [x] Scripts ask for work without a terminal through `koteli-cli ask`;
  only agents create tasks ([ADR-0012](../adr/0012-sessions-own-orchestration.md))

### 1.3 AI-Driven Task Decomposition
- [x] AI chat agent creates sub-tasks from user intent: daemon turns call
  `run_coding_task`, which submits a coding task to the pipeline
  ([ADR-0006](../adr/0006-chat-delegates-coding-tasks.md)); the client-side
  `run_agent_task` is removed
- [x] Sub-agent results return to the conversation as the tool result
- [x] Sub-agent progress streams into the conversation while it runs:
  daemon turns publish `run_coding_task` progress (`ToolProgress`) from the
  task's own events — thinking steps, tool calls, outputs —
  sampled at 1 Hz, display-only, never into history

### 1.4 Generalize Agent Behavior
- [x] Remove code-specific system prompts (Cargo.toml, binary crate, etc.) — generic worker prompt; Rust/binary text only for `.rs`/`Cargo.toml` targets
- [x] Make tool selection data-driven rather than hardcoded — `planned_turn_tools` table with parity test over the permission matrix
- [x] Support non-code outputs (reports, analysis, research notes) — non-Rust workspaces skip cargo checks; markdown/data tasks validate and merge

## Phase 2: Node Graph Visualization

**Goal:** Live orchestration visualization showing every agent as an inspectable node.

### 2.1 Agent Node Data Model
- [x] Add graph event values and a TUI-owned accumulated graph model
- [x] Publish `AgentNodeSpawned`, `AgentNodeThinking`, `AgentNodeToolCall`, and
  `AgentNodeOutput`
- [x] Include graph events in the all-events SSE stream

### 2.2 TUI Graph View
- [x] `Mode::Graph`, graph model, event handling, and renderer in `koteli`
- [x] `j`/`k` or arrow navigation and Enter detail expansion
- [x] Thinking, tool-call, and output accumulation
- [x] Live update through the daemon TCP event subscription
- [x] Canonical cross-client graph state — the daemon keeps the graph and
  serves it as snapshots (`graph.snapshot`, `GET /api/graph`); the TUI, GUI,
  and dashboard start from it
- [x] Accessibility and large-graph behavior — a full graph drops finished
  agents first; the dashboard canvas walks the tree by keyboard, pans to
  the focused card, announces workers that need a human, and honours
  reduced motion. The GUI canvas stays out of screen readers' reach until
  GPUI has an accessibility API ([gaps](../../dev/gaps.md))

### 2.3 Web Dashboard Graph
- [x] Enhance SPA with canvas/SVG node graph — SVG tree per task (with the
  task's descendants) and across tasks, started from the daemon's graph
  snapshot on load
- [x] Click nodes to expand details panel
- [x] Same event-driven live updates

### 2.4 Sessions Own the Graph ([ADR-0012](../adr/0012-sessions-own-orchestration.md))
- [x] A task records the session whose agent created it; children and retries inherit it
- [x] A graph per session, rooted at the session's chat agent, which can be steered there
- [x] Only agents create tasks: remove every human task-creation path
- [x] Task lists and the all-agents view stay as an overview that names each task's session

## Phase 3: General-Purpose Tool Ecosystem

Status: **Partial** — the research tools `web_search` and `web_fetch`, the
`data_analyze` summaries and text charts, the `transform_content` /
`generate_document` recipes, `describe_image` and `create_image`, and
operator-declared command tools exist; email and calendar integrations are
Future.

**Goal:** Make koteli useful for non-developers with a rich tool ecosystem.

### 3.1 Research & OSINT Tools
- [x] `web_search` — Search web, return results
- [x] `web_fetch` — Fetch URL and extract its readable content (summarizing
  is left to the model)
- [x] `data_analyze` — Process CSV/JSON data, produce charts: `format:
  'vega'` returns a Vega-Lite bar spec and `'svg'` an SVG bar chart of the
  first numeric column (text only, bucket-capped to fit the tool byte
  budget); rendered-image charts remain Future

### 3.2 Creative & Writing Tools

Status: **Partial** — rewriting and document production run as recipes over
`read_file`/`write_file` (see the non-code writing recipes in the
conversational-agent docs); `describe_image` asks the turn's model about a
workspace image, and `create_image` generates one through a configured
`[image]` endpoint.

- [x] `generate_document` — Produce structured markdown/text documents (recipe over `write_file`)
- [x] `create_image` — Generate or describe images: `describe_image`
  (read-gated) and `create_image` (write and web, with a daemon `[image]`
  endpoint), both in daemon turns
- [x] `transform_content` — Rewrite, translate, summarize (recipe over `read_file`/`write_file`)

### 3.3 Integration Tools
- [ ] `read_email` / `send_email` (optional, with auth)
- [ ] `read_calendar` / `schedule_event` (optional)
- [x] Plugin system for custom tools — operator-declared `[[command_tool]]`
  entries run as argv on the `bash` runner; Model Context Protocol servers
  are not supported

## Phase 4: Advanced Orchestration

Status: **Partial**; the checked items below are built. The orchestration
direction is [ADR-0013](../adr/0013-adaptive-orchestration.md): the system
chooses how each task runs. Its slices lead this phase; they depend on the
Semantic World state, the agent-to-agent permission model, and the cognition
model as the
[design](../core/adaptive-orchestration.md#dependencies-and-delivery-order)
lists.

**Goal:** Adaptive orchestration, recursive agent spawning, negotiation, persistent memory for complex multi-agent workflows.

### 4.0 Adaptive Orchestration ([ADR-0013](../adr/0013-adaptive-orchestration.md))
- [x] AO1 Task descriptor, risk model, and acceptance criteria
- [ ] AO2 Decision sequence and deterministic policy engine (replaces the file-count routing rule) — policy, coupling-aware routing, and the LLM gateway for unknown coupling built, and the delegation report and the clients' task details state the plan, and targets that link to or name each other stay together, including Python, JS/TS (with `@/`-style aliases), Rust (across workspace crates), Go, and C/C++ imports, and the gateway's and the review's tokens count against the task's budget; other languages and aliases open
- [ ] AO3 Execution plans for Single, Small Multi-Agent, and Full Orchestrated — steps grouped by coupling built; steps share the task's token budget; roles and per-step permissions open
- [ ] AO4 Authority protocol: agent identity, role, task scope, typed capabilities — typed grants, spawn admission, expiry and revocation, and the human-only `approve:unverified-merge` grant built; other `approve:` grants and A2A messages open
- [ ] AO5 State delta protocol and Shared State & Evidence Store — system-derived progress, critical, and evidence deltas to a delegating chat, and per-task check evidence in the runtime, shown by `koteli-cli task status` and `task list`, built; decision deltas, acknowledgments, and the store open
- [ ] AO6 Evidence-based verification, completion gates, runtime re-evaluation — system-derived verification states per task and a completion gate that asks the delegating human before a high-risk change below `VERIFIED` merges built, and a once-per-task re-plan that joins coupled steps when a sub-task's failed checks name a sibling's file, and re-assessing risk from the files a change wrote, built; other re-evaluation triggers and escalation open
- [ ] AO7 Full Orchestrated: specialist contexts, independent review, conflict resolution — a grounded independent review of high-risk changes against their acceptance criteria, optionally on its own reviewer model and with specialist checks per risk factor, and the implementer's disputes of its findings, built; specialist implementers and other conflict resolution open
- [ ] AO8 Evaluation and tuning of mode selection against real tasks — an offline end-to-end benchmark of scripted scenarios with a scorecard built; real tasks and models, and tuning, open

### 4.1 Recursive Agent Spawning
Spawning is a `spawn:` grant inside a compiled plan
([plan](../../.agents/plans/2026-10-28-recursive-spawning.md)).
- [x] Agents can create sub-agents within their capability domain — the implementer of a directory step hands files to children with `spawn_subtask`
- [x] Bounded recursion depth (configurable) — `[orchestration] max_depth` (default 3) and `max_children_per_task` (default 4)
- [x] Parent responsible for sub-agent output — a parent's verification includes its own checks and every descendant's, and a failed parent's report names the files its sub-tasks committed
- [x] Sub-agent lifecycle tied to parent — an attempt that ends without a commit cancels its unfinished children

### 4.2 Agent Negotiation
The first negotiation is between an implementer and the independent review
([plan](../../.agents/plans/2026-10-29-review-disputes.md)).
- [x] Agents can present proposals and evidence — an implementer disputes a review finding with a quoted line of its change (`dispute_review`), and the next review weighs it
- [ ] Voting and arbitration mechanisms — a human arbitrates a finding both sides still ground, at the completion gate; voting among more agents and an LLM judge open
- [ ] Resolution strategies (priority, evidence, escalation) — evidence (only a quoted line of the change counts, once per criterion) and escalation to the delegating human built; priority open

### 4.3 Persistent Memory
- [ ] SQLite-backed memory storage
- [ ] Cross-session agent memory
- [ ] Semantic caching of agent outputs

### 4.4 Multi-User Support
- [ ] Shared workspaces
- [ ] Agent output sharing
- [ ] Collaborative orchestration

## Semantic World track

Status: **Partial**; only the checked items below are built. The
architectural direction is accepted by
[ADR-0010](../adr/0010-semantic-world-direction.md); design in
[`docs/semantic/`](../semantic/overview.md). It runs beside the product phases
above: they decide what koteli does, this track decides how it knows.

```text
Agent runtime → orchestration → Semantic World → context compilation
  → cognitive transactions → persistent, verifiable cognition
```

### S1 Semantic foundation
- [ ] [Semantic World](../semantic/semantic-world.md), [semantic blocks](../semantic/semantic-block.md), [entities](../semantic/entity-model.md), and versioned [world state](../semantic/world-state.md)
- [ ] Explicit `UNKNOWN`, `CONFLICT`, and `STALE` states with provenance
- [x] Structural code entities as a syntactic graph with edge provenance ([ADR-0007](../adr/0007-syntactic-code-graph.md)) — a precursor, not yet entities

### S2 Cognitive boundary
- [ ] [Cognitive state](../semantic/cognitive-state.md), the [semantic agent](../semantic/semantic-agent.md) interface, and [interaction routing](../semantic/interaction-routing.md)
- [ ] Task vs conversation separation
- [x] First [Context Compiler](../semantic/context-compiler.md) projection: the worker code map ([ADR-0008](../adr/0008-graph-projected-worker-context.md))

### S3 Verification and consistency
- [ ] [Evidence graph](../semantic/evidence-graph.md), [causal graph](../semantic/causal-graph.md), and [cognitive transactions](../semantic/cognitive-transaction.md)
- [ ] Versioned world state and dependency-aware invalidation
- [ ] Adversarial verification (prover, falsifier, deterministic judge)

### S4 Runtime integration
- [ ] Semantic objects on the event system, scheduler, repository, and task projections
- [ ] Semantic handoff between agents and [semantic memory](../semantic/semantic-memory.md) with lifecycle management

### S5 Adaptive orchestration
Delivered by [Phase 4.0](#40-adaptive-orchestration-adr-0013) ([ADR-0013](../adr/0013-adaptive-orchestration.md)).
- [ ] Capability profiling and model routing on measured task characteristics
- [ ] Specialized agents
- [ ] Lightweight routing for simple interactions; full orchestration only for complex tasks

The goal is not to make every interaction complex, but to make complexity
available when a task needs it while conversation and simple tasks stay cheap.

## Anti-Patterns to Avoid

- Building distributed features before the single-process version works
- Letting AI drive the runtime (AI is cognition, not infrastructure)
- Shared mutable state between agents
- Giving agents unrestricted access
- Making the system synchronous (blocking on AI responses)
- Premature optimization (start simple, measure, then optimize)
- Rigid task categories that limit what the system can do (TaskKind replaced with String)
- Forcing users through CLI commands when chat is more natural

## Related documents

- [Vision](../vision/vision.md)
- [Semantic architecture overview](../semantic/overview.md)
- [Architecture](../architecture/architecture.md)
- [Node graph — live agent orchestration visualization](../operations/node-graph.md)
