---
title: Implementation Gaps
subtitle: What the docs describe vs. what actually exists
last_updated: 2026-07-25
---

# Implementation Gaps

Many documents in `docs/` describe aspirational architecture and behavior as if already
implemented. This document lists every feature that is **not yet built**, grouped by subsystem.

**Symbol key:**
- 🟢 **Done** — implemented, tested, working
- 🟡 **Partial** — interface exists but implementation is incomplete
- 🔴 **Stub** — placeholder/framework only, no real behavior
- ⚪ **Design** — documented but zero code exists
- ❌ **Not started** — not even designed yet

---

## Agent Hierarchy (aspirational: docs/agents/agent-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Root Coordinator agent | ⚪ Design | No coordinator agent exists. Task dispatch is direct via `Runtime::spawn_agent`. |
| Domain Lead agent | ⚪ Design | Only one agent role (`AgentRole::Worker`) exists. No domain ownership model. |
| Code worker agent | 🟢 Done | `CodeWorkerAgent` executes validated one-writable-file tasks through an injected `SamplingBackend`, uses the shared tool loop and a capability-scoped repository, and reports deterministic changes. No generic/mock worker alias remains. |
| Reviewer / Planner / Tester agents | ⚪ Design | Not implemented in any form. |
| Agent lifecycle FSM (8 states) | ⚪ Design | Real state is `TaskState` (9 states: Pending→Cancelled). No `AgentState` FSM exists. Agent lifecycle is: spawn → execute → complete/fail → destroy. |
| Suspension mechanism | ⚪ Design | No agent suspension exists. Cancellation sends shutdown message; no resume/pause. |
| Spawn conditions (complexity, impact) | ⚪ Design | All tasks are treated equally; no complexity scoring. |

## Memory (aspirational: docs/agents/memory-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `MemoryStore` trait | 🟡 Partial | Trait defined in `crates/agents/src/memory.rs` but has no implementations. |
| Global Memory (persistent SQL) | ⚪ Design | Not implemented. |
| Domain Memory (per-lead) | ⚪ Design | Not implemented. |
| Task Memory (per-worker) | ⚪ Design | Not implemented. |
| Ephemeral Context | ⚪ Design | Not implemented. |
| Structural Memory (tree-sitter AST) | ⚪ Design | Tree-sitter crate referenced in `kxai-semantic` but has stub parser structs only. No structural memory. |
| Episodic Memory (append-only log) | ⚪ Design | Not implemented. |
| Context Assembly algorithm (7-step) | ⚪ Design | Agent receives raw file content + Cargo.toml. No pruning, no semantic retrieval, no relevance scoring. |
| Cache strategy (L1/L2/L3) | ⚪ Design | Not implemented. |

## Semantic Analysis (aspirational: docs/operations/semantic-indexing.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `kxai-semantic` crate | 🔴 Stub | Parser structs defined, `lib.rs` has stub functions. No working code. |
| AST Parser (tree-sitter) | 🔴 Stub | Tree-sitter dependency exists in Cargo.toml but no integration code. |
| Symbol Table | ⚪ Design | Not implemented. |
| Dependency Graph | ⚪ Design | Not implemented. |
| Call Graph | ⚪ Design | Not implemented. |
| Ownership Graph | ⚪ Design | Not implemented. |
| Impact Analysis Engine | ⚪ Design | Not implemented. |
| Semantic Index Cache | ⚪ Design | Not implemented. |

## Model Router (aspirational: docs/operations/model-router.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Model tier definitions (Fast/Balanced/Powerful/Specialized) | ⚪ Design | No tier system. Provider chosen via flat `--llm-provider` CLI flag. |
| Task-to-model mapping | ⚪ Design | All tasks use the same configured provider. |
| Complexity scoring (10 factors) | ⚪ Design | Not implemented. |
| Cost tracking + escalation | ⚪ Design | Not implemented. |
| Multi-provider routing | ⚪ Design | Each process uses a single provider. No fallback chain. |

## Node Graph (aspirational: docs/operations/node-graph.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `AgentNodeSpawned` event | 🟢 Done | Added in this session — includes `id`, `parent_id`, `label`, `task_id`. |
| `AgentNodeThinking` event | 🟢 Done | Published after each AI think turn and carries `task_id` for task filters. |
| `AgentNodeToolCall` event | 🟢 Done | Published per tool execution and carries `task_id` for task filters. |
| `AgentNodeOutput` event | 🟢 Done | Published on agent completion and carries `task_id` for task filters. |
| `Mode::Graph` in kxai-tui | 🟡 Partial | TUI renders live agent nodes with task-scoped navigation. |
| Web dashboard canvas/SVG graph | ❌ Not started | SPA dashboard has table view only. |
| gpui graph view in kxai-gui | ❌ Not started | GUI is blocked on GPU deps. |
| AgentNodeStore (in-memory graph state) | 🟡 Partial | TUI accumulates graph state locally; shared store/API not implemented. |
| Expandable detail panels | 🟡 Partial | TUI nodes can expand/collapse; richer detail panels are not implemented. |
| Live arrow-key navigation | 🟡 Partial | TUI supports keyboard navigation; web/GUI navigation is not implemented. |

## Workflow Pipeline (aspirational: docs/core/workflow.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Task creation + scheduling | 🟢 Done | Full lifecycle: create → queue → dispatch → spawn → execute → complete/fail. |
| Repository snapshot | 🟢 Done | `FilesystemRepository::snapshot()` works. |
| LLM-based AI Think | 🟢 Done | Task execution uses the configured `SamplingBackend`; the `mock` selector uses deterministic `OfflineBackend`. |
| Validation pipeline (6 stages) | 🔴 Stub | `ValidationPipeline` struct defined in `kxai-infrastructure` but most checks are no-ops. |
| Commit proposal + merge | 🟡 Partial | `WorkflowDriver` completes tasks. `CommitProposal`/`CommitAccepted` events fire. No real merge conflict resolution. |
| Rollback | 🟢 Done | `RollbackInitiated` event exists. Rollback path works via snapshot restore. |
| Sandbox isolation (git worktree) | ⚪ Design | Not implemented. |
| Container sandbox | ⚪ Design | Not implemented. |

## Scheduler (aspirational: docs/core/scheduler.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Basic priority queue | 🟢 Done | Tasks scheduled by priority order. |
| Dependency-aware scheduling | 🟢 Done | `TaskBlocked` event when deps not met, auto-dispatch when deps complete. |
| Parallel execution | 🟡 Partial | `dispatch_pending` loop spawns agents concurrently for non-blocked tasks. |
| Semantic conflict detection in scheduler | ⚪ Design | Not implemented — depends on semantic index. |
| Domain resource limits | ⚪ Design | No domain model exists. |
| Complex priority scoring (deadline urgency, depth, etc.) | ⚪ Design | Simple u8 priority only. |
| Deadlock detection | ⚪ Design | Not implemented. |

## Consistency Model (aspirational: docs/core/consistency-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| File-level snapshot isolation | 🟡 Partial | Workers have private write overlays and original-content hashes, but uncached reads still fall through to the live base repository; stable snapshot reads/rebase are not implemented. |
| Semantic locking | ⚪ Design | Not implemented — depends on semantic index. |
| MVCC semantics with rebase | ⚪ Design | Snapshots are flat copies; no rebase. |
| 5-level conflict detection | ⚪ Design | No conflict detection beyond basic file-level checks. |
| Consistency levels (Strong/Eventual/Causal) | ⚪ Design | Not implemented. |

## Event System (aspirational: docs/core/event-system.md)

| Component | Status | Reality |
|-----------|--------|---------|
| EventBus (in-process broadcast) | 🟢 Done | Bounded cursor journal plus observational broadcasts. |
| EventRecord with timestamp + reasoning | 🟢 Done | Full event sourcing model. |
| TCP/SSE event streaming | 🟢 Done | Cursor frames, retained replay, explicit gaps, and snapshot-resync contract. |
| Application event service | 🟢 Done | Connection-owned filtered subscriptions; no global socket fan-out registry. |
| In-process event filters | 🟢 Done | Exact/task/agent/failure filters are observational; runtime correctness uses reliable outcomes. |
| Distributed event bus (NATS/Redis) | ⚪ Design | Not implemented. |

## Repository (aspirational: docs/core/repository-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `FilesystemRepository` | 🟢 Done | Working with read/write/snapshot/rollback. |
| `InMemoryRepository` | 🟢 Done | Used by volatile self-contained paths and tests. |
| Per-worker write overlay | 🟢 Done | `WorkspaceRepository` keeps tool writes private until validation and workflow commit. |
| `GitRepository` (gitoxide/libgit2) | ⚪ Design | Not implemented. |
| `VirtualRepository` | ⚪ Design | Not implemented. |
| Tree store | 🟢 Done | Content-addressed blob store with path→hash mapping. |
| Container sandbox repository | ⚪ Design | Not implemented. |

## Observability (aspirational: docs/operations/observability.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `tracing` spans + structured logging | 🟢 Done | INFO/ERROR spans at key lifecycle points. |
| Daemon HTTP dashboard | 🟢 Done | SPA with task list + detail + submit form. |
| Agent tree visualization | ⚪ Design | Not implemented. |
| Per-agent metrics (tokens, latency, etc.) | 🟡 Partial | `AIThinkCompleted` carries token_usage + latency_ms. No aggregation or query API. |
| Reasoning log viewer | ⚪ Design | Not implemented — reasoning is attached to EventRecord but not viewable in UI. |
| Distributed tracing (OpenTelemetry) | ⚪ Design | Not implemented. |
| Prometheus/metrics endpoint | ⚪ Design | Not implemented. |

## Security Model (aspirational: docs/core/security-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Tool permissions (read/write) | 🟢 Done | `ToolPermissions` on `Task`, enforced by application-owned capability wrapping, permission-specific worker context/tools, and repository checks. |
| Sandbox isolation (temp dir) | 🟡 Partial | Workers use an in-memory write overlay with file/capability scope enforcement; this is not OS-, temp-directory-, worktree-, or container-level isolation. |
| Sandbox (git worktree) | ⚪ Design | Not implemented. |
| Sandbox (container) | ⚪ Design | Not implemented. |
| Sandbox (Firecracker microVM) | ⚪ Design | Not implemented. |
| Capability-based agent permissions | 🟢 Done | `CapabilityEnforcer` wraps worker overlays, denies empty grants by default, and checks proposal actions according to task file scopes. |
| Signed capability grants | ⚪ Design | Not implemented. |
| Audit trail (security events) | ⚪ Design | Not implemented beyond EventBus log. |

## MCP / Distributed Protocol (aspirational: docs/mcp/architecture.md)

| Component | Status | Reality |
|-----------|--------|---------|
| TCP IPC protocol | 🟢 Done | Length-prefixed JSON frames. |
| HTTP REST + SSE | 🟢 Done | Axum server on `--http-port`. |
| MCP Node hierarchy (NodeId/Rank) | ⚪ Design | Not implemented. |
| Signed Capability/CapabilityGrant | ⚪ Design | Not implemented. |
| A2A peer connections | ⚪ Design | Not implemented. |
| Log Store (distributed) | ⚪ Design | Not implemented. |
| Log-driven context assembly | ⚪ Design | Not implemented. |

## Daemon (kxaid)

| Component | Status | Reality |
|-----------|--------|---------|
| TCP listener + connection handler | 🟢 Done | Focused connection/dispatch/chat/subscription/response adapters. |
| Task submission via RPC | 🟢 Done | Creates Task, dispatches to Runtime. |
| Task/agent listing RPCs | 🟢 Done | Calls immutable application services. |
| Cancel/retry (TCP + HTTP) | 🟢 Done | Sends real CancelTask / re-submit. |
| SSE event stream | 🟢 Done | Cursor replay, Last-Event-ID, and explicit resync gaps. |
| Event subscriptions | 🟢 Done | Connection-owned streams; no global SubscriberRegistry. |
| Event filtering | 🟢 Done | Application-owned all/task/agent filters. |
| Real LLM agent execution | 🟢 Done | Uses the configured `SamplingBackend`; `OfflineBackend` completes locally when the `mock` provider is selected. |
| Config loading | 🟢 Done | Strict application resolver, offline mock default, CLI/file/env precedence. |
| Port file discovery | 🟢 Done | Conditional project/user endpoint write/remove. |
| Rate limiting | ❌ Not started | No request throttling on TCP or HTTP. |

## CLI (kxai)

| Component | Status | Reality |
|-----------|--------|---------|
| `kxai` (default — chat) | 🟢 Done | Opens interactive chat with mock provider. |
| `kxai task create` (self-contained) | 🟢 Done | Full implementation with event streaming. |
| `kxai task create --connect` | 🟢 Done | Submits via DaemonClient + EventStream. |
| `kxai chat` (explicit) | 🟢 Done | Interactive readline session. |
| `kxai start` (daemon mode) | 🟢 Done | Loop with heartbeat + ctrl-c. |
| `kxai task list/status/cancel/retry` | 🔴 Stub | Auto-detect daemon but limited/no output. |
| `kxai config/trace/agent` | 🔴 Stub | Placeholder only. |
| Chat agent `run_agent_task` tool | ❌ Not started | Sub-agent spawning not wired into chat agent. |
| `/undo` command | ❌ Not started | Not built. |
| `kxai agent inspect` | ❌ Not started | No RPC on daemon. |

## Compaction

| Component | Status | Reality |
|-----------|--------|---------|
| `/compact` deterministic chat compaction | 🟢 Done | TUI slash command calls `App::compact_chat_session()`, keeps the last 5 messages, inserts `ChatModel::default_compaction_summary(5)`, archives removed messages to `.kxai/session/{uuid}/compactions/{ts}-raw.jsonl`, and resets session token usage to 0. No LLM call is made. |
| LLM-backed session compaction wiring | 🟡 Partial | `PipelineOrchestrator::run_session_compaction(..., compact_backend, ...)` and `llm_extract` exist, but the slash command does not call them and there is no user-facing deep/LLM compaction mode. |
| Smart pipeline / CCR retrieval surface | 🟡 Partial | `apps/tui/src/compaction/` has transform and CCR helper code, including in-memory/file/no-op CCR stores. There is no SQLite CCR backend, no `read_compacted_log` tool, and no `/compact deep` command. |

## TUI (kxai-tui)

| Component | Status | Reality |
|-----------|--------|---------|
| Daemon connect + subscribe | 🟢 Done | Async via mpsc channel. |
| Task list view | 🟢 Done | Table with ID/desc/kind/state/created. |
| Task detail view | 🟢 Done | Info pane + 100-event log. |
| Chat mode | 🟢 Done | Conversation pane + collapsible tool log. |
| Node graph view (`Mode::Graph`) | 🟡 Partial | Renders live agent nodes with task-scoped navigation. |
| Submit form | 🔴 Stub | Not implemented. |
| Keyboard navigation | 🟢 Done | j/k, Enter, Esc, r, c, t, q. |
| Auto-refresh | 🟢 Done | 5-second timer. |

---

## Documents with Gaps

The following `docs/` files describe features that are largely or entirely aspirational.
Readers should cross-reference with this file and with `docs/architecture/architecture.md`
("Notable Absences" section) for accurate status.

| Document | % Aspirational | Key Gaps |
|----------|---------------|----------|
| `docs/agents/agent-model.md` | ~90% | Entire agent hierarchy, lifecycle FSM, suspension |
| `docs/agents/memory-model.md` | ~95% | All 4 memory layers, context assembly, cache strategy |
| `docs/operations/semantic-indexing.md` | ~95% | All analysis pipelines (symbol table, call graph, impact) |
| `docs/operations/model-router.md` | ~95% | Tier system, complexity scoring, cost tracking |
| `docs/operations/node-graph.md` | ~60% | Events exist; store, TUI view, web view, GUI pending |
| `docs/operations/observability.md` | ~85% | Agent tree, reasoning log viewer, metrics, distributed tracing |
| `docs/operations/knowledge-compression.md` | ~95% | Entire pipeline depends on semantic index + memory |
| `docs/operations/project-manager.md` | ~95% | Agent conventions for agents that don't exist |
| `docs/mcp/architecture.md` | ~95% | Distributed node model, signed grants, A2A, Log Store |
| `docs/core/workflow.md` | ~40% | Validation pipeline, sandbox, merge resolution |
| `docs/core/scheduler.md` | ~50% | Semantic conflict detection, complex priority, deadlock detection |
| `docs/core/consistency-model.md` | ~80% | Semantic locking, MVCC rebase, 5-level conflict detection |
| `docs/core/event-system.md` | ~60% | Agent subscriptions, distributed event bus |
| `docs/core/repository-model.md` | ~50% | Git/Virtual backends, container sandbox |
| `docs/core/security-model.md` | ~70% | Container/microVM sandbox, capability grants, audit trail |
| `docs/quality/coding-restriction.md` | ~70% | Referenced agent types (Domain Lead, Coordinator) don't exist |
| `docs/quality/error-handling.md` | ~60% | Agent error handling, error cascading, poisoned state |
| `docs/quality/failure-mode.md` | ~70% | Detection mechanisms reference non-existent components |

---

## What Is Actually Working

For a positive view of what's real and tested, see:

- `docs/architecture/architecture.md` — has an honest "Notable Absences" section
- `docs/glossary.md` — many entries marked "(Design / not yet implemented)"
- `dev/status.md` — current build and test status
- `dev/progress.md` — per-component completion tracking
